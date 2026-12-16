use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use chrono::{SecondsFormat, Utc};
use reqwest::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use rust_wa_core::config::{Config, split_csv_list};
use rust_wa_core::db::devices::DeviceRepo;
use rust_wa_core::db::pool::now_rfc3339;
use rust_wa_core::db::webhooks::{MAX_WEBHOOK_RESPONSE_BODY_BYTES, WebhookRepo};
use rust_wa_core::domain::{
    BackendEvent, CreateWebhookDeliveryInput, DeviceRecord, WebhookDeliveryRecord,
    WebhookTestRequest,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::{
    validate_outbound_url, validate_outbound_url_classified, validate_webhook_headers,
};
use tokio::sync::{Mutex, Notify, Semaphore, broadcast, watch};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::webhook::filter::{extract_device_webhook_events, should_dispatch_event};
use crate::webhook::payload::{build_test_webhook_event, serialize_backend_event};
use crate::webhook::signer::{sign_hub_signature, sign_webhook_signature};

pub const DEFAULT_WEBHOOK_CONCURRENCY: usize = 32;
pub const DEFAULT_WEBHOOK_TIMEOUT_SECS: u64 = 10;
pub const DEFAULT_WEBHOOK_POLL_INTERVAL_MS: u64 = 2000;

#[derive(Debug, Clone)]
pub struct WebhookDispatcherConfig {
    pub max_concurrent_deliveries: usize,
    pub request_timeout: Duration,
    pub poll_interval: Duration,
    pub backoff_base: Duration,
}

impl Default for WebhookDispatcherConfig {
    fn default() -> Self {
        Self {
            max_concurrent_deliveries: DEFAULT_WEBHOOK_CONCURRENCY,
            request_timeout: Duration::from_secs(DEFAULT_WEBHOOK_TIMEOUT_SECS),
            poll_interval: Duration::from_millis(DEFAULT_WEBHOOK_POLL_INTERVAL_MS),
            backoff_base: Duration::from_secs(1),
        }
    }
}

#[derive(Debug, Clone)]
struct ResolvedTargetSettings {
    secret: String,
    custom_headers: Vec<(String, String)>,
    insecure_skip_verify: bool,
}

#[derive(Debug, Clone)]
struct ResolvedDispatchTargets {
    urls: Vec<String>,
    allowed_events: Vec<String>,
    ignore_jids: Vec<String>,
}

/// Asynchronous SSRF-safe webhook dispatcher with HMAC-SHA256 dual signing,
/// bounded concurrency, exponential backoff, and persistent SQLite recovery polling.
#[derive(Clone)]
pub struct WebhookDispatcher {
    pool: sqlx::SqlitePool,
    config: Arc<Config>,
    dispatcher_config: WebhookDispatcherConfig,
    semaphore: Arc<Semaphore>,
    in_flight: Arc<Mutex<HashSet<String>>>,
    notify: Arc<Notify>,
    tasks: Arc<StdMutex<Vec<JoinHandle<()>>>>,
}

impl WebhookDispatcher {
    pub fn new(pool: sqlx::SqlitePool, config: Arc<Config>) -> Self {
        Self::with_config(pool, config, WebhookDispatcherConfig::default())
    }

    pub fn with_config(
        pool: sqlx::SqlitePool,
        config: Arc<Config>,
        dispatcher_config: WebhookDispatcherConfig,
    ) -> Self {
        let concurrency = dispatcher_config.max_concurrent_deliveries.max(1);
        Self {
            pool,
            config,
            dispatcher_config,
            semaphore: Arc::new(Semaphore::new(concurrency)),
            in_flight: Arc::new(Mutex::new(HashSet::new())),
            notify: Arc::new(Notify::new()),
            tasks: Arc::new(StdMutex::new(Vec::new())),
        }
    }

    pub fn pool(&self) -> &sqlx::SqlitePool {
        &self.pool
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Spawn the background event subscriber + persistent DB recovery poller.
    /// Returns `(JoinHandle, shutdown_tx)`; send `true` on `shutdown_tx` to stop cleanly.
    pub fn spawn(
        &self,
        event_rx: broadcast::Receiver<BackendEvent>,
    ) -> (JoinHandle<()>, watch::Sender<bool>) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let dispatcher = self.clone();
        let handle = tokio::spawn(async move {
            dispatcher.run(event_rx, shutdown_rx).await;
        });
        (handle, shutdown_tx)
    }

    /// Run both the live `BackendEvent` subscriber and the persistent DB poller until shutdown.
    pub async fn run(
        &self,
        mut event_rx: broadcast::Receiver<BackendEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        info!("WebhookDispatcher started");

        // Immediate startup recovery of any pending deliveries from previous runs.
        if let Err(err) = self.poll_due_once().await {
            warn!(error = %err, "initial webhook recovery poll failed");
        }

        let mut poll_ticker = tokio::time::interval(self.dispatcher_config.poll_interval);
        poll_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        'run_loop: loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        info!("WebhookDispatcher shutting down");
                        break 'run_loop;
                    }
                }
                recv = event_rx.recv() => {
                    match recv {
                        Ok(event) => {
                            let dispatcher = self.clone();
                            let handle = tokio::spawn(async move {
                                if let Err(err) = dispatcher.handle_event(&event).await {
                                    warn!(
                                        event = event.event_name(),
                                        device_id = event.device_id(),
                                        error = %err,
                                        "failed to handle webhook event"
                                    );
                                }
                            });
                            self.track_task(handle);
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!(skipped = skipped, "WebhookDispatcher lagged on event broadcast");
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            debug!("WebhookDispatcher event channel closed; continuing DB poller until shutdown");
                            // Wait for shutdown while still polling DB
                            loop {
                                tokio::select! {
                                    changed = shutdown.changed() => {
                                        if changed.is_err() || *shutdown.borrow() {
                                            info!("WebhookDispatcher shutting down");
                                            break 'run_loop;
                                        }
                                    }
                                    _ = self.notify.notified() => {
                                        if let Err(err) = self.poll_due_once().await {
                                            warn!(error = %err, "webhook poll failed");
                                        }
                                    }
                                    _ = poll_ticker.tick() => {
                                        if let Err(err) = self.poll_due_once().await {
                                            warn!(error = %err, "webhook poll failed");
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                _ = self.notify.notified() => {
                    if let Err(err) = self.poll_due_once().await {
                        warn!(error = %err, "notified webhook poll failed");
                    }
                }
                _ = poll_ticker.tick() => {
                    if let Err(err) = self.poll_due_once().await {
                        warn!(error = %err, "periodic webhook poll failed");
                    }
                }
            }
        }

        self.drain_tasks(Duration::from_secs(5)).await;
    }

    /// Filter, persist, and trigger immediate fast-path delivery for a [`BackendEvent`].
    pub async fn handle_event(
        &self,
        event: &BackendEvent,
    ) -> Result<Vec<WebhookDeliveryRecord>, AppError> {
        if event.is_ephemeral_auth_event() {
            return Ok(Vec::new());
        }

        let device_id = event.device_id();
        let device = if device_id.is_empty() {
            None
        } else {
            DeviceRepo::get_optional(&self.pool, device_id).await?
        };

        let resolved = self.resolve_targets(device.as_ref());
        if resolved.urls.is_empty() {
            return Ok(Vec::new());
        }

        if !should_dispatch_event(event, &resolved.allowed_events, &resolved.ignore_jids) {
            return Ok(Vec::new());
        }

        let (_, payload_json) = serialize_backend_event(event)?;
        let now = now_rfc3339();
        let max_attempts = i64::from(self.config.webhook_max_retries.max(1));

        let mut records = Vec::with_capacity(resolved.urls.len());
        for target_url in resolved.urls {
            let id = Uuid::new_v4().to_string();
            let record = WebhookRepo::enqueue(
                &self.pool,
                CreateWebhookDeliveryInput {
                    id,
                    device_id: device_id.to_string(),
                    event_type: event.event_name().to_string(),
                    target_url,
                    payload_json: payload_json.clone(),
                    max_attempts,
                    next_attempt_at: now.clone(),
                },
            )
            .await?;

            self.spawn_delivery(record.clone(), None);
            records.push(record);
        }

        Ok(records)
    }

    /// Dispatch a synthetic `webhook.test` event immediately and return the updated delivery row.
    pub async fn dispatch_test_webhook(
        &self,
        device_id: Option<&str>,
        req: WebhookTestRequest,
    ) -> Result<WebhookDeliveryRecord, AppError> {
        let device = match device_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(id) => Some(DeviceRepo::get(&self.pool, id).await?),
            None => None,
        };

        let target_url = req
            .url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .or_else(|| {
                device
                    .as_ref()
                    .and_then(|d| d.webhook_url.as_deref())
                    .map(split_csv_list)
                    .and_then(|mut urls| if urls.is_empty() { None } else { Some(urls.remove(0)) })
            })
            .or_else(|| {
                let mut globals = self.config.global_webhook_urls();
                if globals.is_empty() {
                    None
                } else {
                    Some(globals.remove(0))
                }
            })
            .ok_or_else(|| {
                AppError::InvalidRequest("no webhook url configured or provided".to_string())
            })?;

        // Enforce SSRF validation synchronously so invalid test URLs return 400.
        let _ = validate_outbound_url(&target_url, self.config.allow_private_urls).await?;

        let dev_id = device
            .as_ref()
            .map(|d| d.device_id.clone())
            .unwrap_or_default();
        let dev_jid = device.as_ref().map(|d| d.jid.clone()).unwrap_or_default();

        let event = build_test_webhook_event(dev_id.clone(), dev_jid, None);
        let (_, payload_json) = serialize_backend_event(&event)?;
        let now = now_rfc3339();
        let id = Uuid::new_v4().to_string();

        // Claim in-flight before enqueueing so poll_due_once cannot steal the row without override_secret.
        if !self.try_claim_in_flight(&id).await {
            return Err(AppError::Internal(format!(
                "webhook delivery '{id}' unexpectedly already in flight"
            )));
        }

        let record = match WebhookRepo::enqueue(
            &self.pool,
            CreateWebhookDeliveryInput {
                id: id.clone(),
                device_id: dev_id,
                event_type: event.event_name().to_string(),
                target_url,
                payload_json,
                max_attempts: i64::from(self.config.webhook_max_retries.max(1)),
                next_attempt_at: now,
            },
        )
        .await
        {
            Ok(r) => r,
            Err(err) => {
                self.release_in_flight(&id).await;
                return Err(err);
            }
        };

        let override_secret = req
            .secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        self.deliver_claimed_record(record, override_secret).await;
        WebhookRepo::get(&self.pool, &id).await
    }

    /// Re-queue an existing webhook delivery for immediate retry.
    pub async fn replay_delivery(&self, id: &str) -> Result<WebhookDeliveryRecord, AppError> {
        if !self.try_claim_in_flight(id).await {
            return Err(AppError::InvalidRequest(
                "webhook delivery is currently in flight".to_string(),
            ));
        }
        let record = match WebhookRepo::replay(&self.pool, id).await {
            Ok(r) => r,
            Err(err) => {
                self.release_in_flight(id).await;
                return Err(err);
            }
        };
        let dispatcher = self.clone();
        let record_clone = record.clone();
        let handle = tokio::spawn(async move {
            dispatcher.deliver_claimed_record(record_clone, None).await;
        });
        self.track_task(handle);
        self.notify.notify_one();
        Ok(record)
    }

    /// Poll `webhook_deliveries` for due `pending` rows and dispatch them through the bounded pool.
    /// Returns the number of deliveries dispatched in this poll cycle.
    pub async fn poll_due_once(&self) -> Result<usize, AppError> {
        let now = now_rfc3339();
        let due = WebhookRepo::list_due(&self.pool, &now, 64).await?;
        let mut dispatched = 0usize;

        for record in due {
            if self.try_claim_in_flight(&record.id).await {
                dispatched += 1;
                let dispatcher = self.clone();
                let handle = tokio::spawn(async move {
                    dispatcher.deliver_claimed_record(record, None).await;
                });
                self.track_task(handle);
            }
        }

        Ok(dispatched)
    }

    fn spawn_delivery(&self, record: WebhookDeliveryRecord, override_secret: Option<String>) {
        let dispatcher = self.clone();
        let handle = tokio::spawn(async move {
            dispatcher.deliver_record(&record, override_secret).await;
        });
        self.track_task(handle);
    }

    fn track_task(&self, handle: JoinHandle<()>) {
        let mut guard = match self.tasks.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.retain(|h| !h.is_finished());
        guard.push(handle);
    }

    async fn drain_tasks(&self, timeout: Duration) {
        let drain_fut = async {
            loop {
                let handles = {
                    let mut guard = match self.tasks.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    std::mem::take(&mut *guard)
                };
                if handles.is_empty() {
                    break;
                }
                for handle in handles {
                    let _ = handle.await;
                }
            }
        };

        if tokio::time::timeout(timeout, drain_fut).await.is_err() {
            warn!(
                timeout_secs = timeout.as_secs(),
                "WebhookDispatcher shutdown timed out draining spawned tasks"
            );
            let remaining = {
                let mut guard = match self.tasks.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                std::mem::take(&mut *guard)
            };
            for handle in remaining {
                handle.abort();
            }
        }
    }

    async fn try_claim_in_flight(&self, id: &str) -> bool {
        let mut guard = self.in_flight.lock().await;
        guard.insert(id.to_string())
    }

    async fn release_in_flight(&self, id: &str) {
        let mut guard = self.in_flight.lock().await;
        guard.remove(id);
    }

    /// Execute one delivery attempt for `record` (claiming the in-flight guard and semaphore).
    pub async fn deliver_record(
        &self,
        record: &WebhookDeliveryRecord,
        override_secret: Option<String>,
    ) {
        if !self.try_claim_in_flight(&record.id).await {
            return;
        }
        self.deliver_claimed_record(record.clone(), override_secret)
            .await;
    }

    async fn deliver_claimed_record(
        &self,
        record: WebhookDeliveryRecord,
        override_secret: Option<String>,
    ) {
        let id = record.id.clone();
        let result = self
            .execute_delivery_attempt(&record, override_secret)
            .await;
        if let Err(err) = result {
            error!(delivery_id = %id, error = %err, "failed to persist webhook delivery outcome");
        }
        self.release_in_flight(&id).await;
    }

    async fn execute_delivery_attempt(
        &self,
        record: &WebhookDeliveryRecord,
        override_secret: Option<String>,
    ) -> Result<(), AppError> {
        let _permit = self
            .semaphore
            .acquire()
            .await
            .map_err(|e| AppError::Internal(format!("webhook semaphore closed: {e}")))?;

        let attempt = record.attempts + 1;

        // Re-validate SSRF on every outbound attempt and pin resolved IPs to prevent DNS rebinding.
        let validated = match validate_outbound_url_classified(
            &record.target_url,
            self.config.allow_private_urls,
        )
        .await
        {
            Ok(v) => v,
            Err(err) => {
                if err.is_retryable() {
                    return self
                        .handle_failure(record, attempt, None, "", &err.message, true)
                        .await;
                }
                return WebhookRepo::mark_failed(
                    &self.pool,
                    &record.id,
                    attempt,
                    None,
                    "",
                    &err.message,
                )
                .await;
            }
        };

        let settings = self
            .resolve_target_settings(&record.device_id, override_secret)
            .await?;

        let mut client_builder = reqwest::Client::builder()
            .timeout(self.dispatcher_config.request_timeout)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&validated.host, &validated.resolved_addrs);

        if settings.insecure_skip_verify {
            client_builder = client_builder.danger_accept_invalid_certs(true);
        }

        let client = client_builder
            .build()
            .map_err(|e| AppError::Internal(format!("failed to build webhook http client: {e}")))?;

        let timestamp = Utc::now().timestamp();
        let raw_body = record.payload_json.as_bytes();
        let hub_sig = sign_hub_signature(&settings.secret, raw_body);
        let webhook_sig = sign_webhook_signature(&settings.secret, timestamp, raw_body);

        let mut headers = HeaderMap::new();
        headers.insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );

        for (k, v) in &settings.custom_headers {
            if let (Ok(name), Ok(val)) = (
                HeaderName::from_bytes(k.as_bytes()),
                HeaderValue::from_str(v),
            ) {
                headers.insert(name, val);
            }
        }

        headers.insert(
            HeaderName::from_static("x-webhook-request-id"),
            HeaderValue::from_str(&record.id)
                .unwrap_or_else(|_| HeaderValue::from_static("invalid")),
        );
        headers.insert(
            HeaderName::from_static("x-webhook-attempt"),
            HeaderValue::from_str(&attempt.to_string())
                .unwrap_or_else(|_| HeaderValue::from_static("1")),
        );
        headers.insert(
            HeaderName::from_static("x-webhook-timestamp"),
            HeaderValue::from_str(&timestamp.to_string())
                .unwrap_or_else(|_| HeaderValue::from_static("0")),
        );
        headers.insert(
            HeaderName::from_static("x-hub-signature-256"),
            HeaderValue::from_str(&hub_sig)
                .unwrap_or_else(|_| HeaderValue::from_static("")),
        );
        headers.insert(
            HeaderName::from_static("x-webhook-signature-256"),
            HeaderValue::from_str(&webhook_sig)
                .unwrap_or_else(|_| HeaderValue::from_static("")),
        );

        let response = client
            .post(validated.url.clone())
            .headers(headers)
            .body(record.payload_json.clone())
            .send()
            .await;

        match response {
            Ok(mut resp) => {
                let status_code = resp.status().as_u16() as i64;
                let is_success = resp.status().is_success();
                let body_str = read_bounded_response_body(&mut resp).await;

                if is_success {
                    WebhookRepo::mark_delivered(
                        &self.pool,
                        &record.id,
                        attempt,
                        status_code,
                        &body_str,
                    )
                    .await
                } else {
                    let retryable =
                        status_code == 408 || status_code == 429 || status_code >= 500;
                    let err_msg = format!("HTTP {status_code}");
                    self.handle_failure(
                        record,
                        attempt,
                        Some(status_code),
                        &body_str,
                        &err_msg,
                        retryable,
                    )
                    .await
                }
            }
            Err(err) => {
                let err_msg = err.to_string();
                self.handle_failure(record, attempt, None, "", &err_msg, true)
                    .await
            }
        }
    }

    async fn handle_failure(
        &self,
        record: &WebhookDeliveryRecord,
        attempt: i64,
        http_status: Option<i64>,
        response_body: &str,
        error_message: &str,
        retryable: bool,
    ) -> Result<(), AppError> {
        if !retryable || attempt >= record.max_attempts {
            return WebhookRepo::mark_failed(
                &self.pool,
                &record.id,
                attempt,
                http_status,
                response_body,
                error_message,
            )
            .await;
        }

        let delay = compute_retry_backoff(attempt, self.dispatcher_config.backoff_base);
        let delay_secs = if delay.is_zero() {
            0i64
        } else {
            ((delay.as_millis() as i64) + 500) / 1000
        }
        .max(i64::from(!delay.is_zero()));
        let next_attempt_at = (Utc::now() + chrono::Duration::seconds(delay_secs))
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        WebhookRepo::schedule_retry(
            &self.pool,
            &record.id,
            attempt,
            http_status,
            response_body,
            error_message,
            &next_attempt_at,
        )
        .await
    }

    fn resolve_targets(&self, device: Option<&DeviceRecord>) -> ResolvedDispatchTargets {
        let global_urls = self.config.global_webhook_urls();
        let global_events = self.config.global_webhook_events();
        let ignore_jids = self.config.global_webhook_ignore_jids();

        if let Some(dev) = device
            && let Some(raw_url) = dev.webhook_url.as_deref()
        {
            let dev_urls = split_csv_list(raw_url);
            if !dev_urls.is_empty() {
                let dev_events = extract_device_webhook_events(&dev.webhook_events);
                let allowed_events = if dev_events.is_empty() {
                    global_events
                } else {
                    dev_events
                };
                return ResolvedDispatchTargets {
                    urls: dev_urls,
                    allowed_events,
                    ignore_jids,
                };
            }
        }

        let allowed_events = if let Some(dev) = device {
            let dev_events = extract_device_webhook_events(&dev.webhook_events);
            if dev_events.is_empty() {
                global_events
            } else {
                dev_events
            }
        } else {
            global_events
        };

        ResolvedDispatchTargets {
            urls: global_urls,
            allowed_events,
            ignore_jids,
        }
    }

    async fn resolve_target_settings(
        &self,
        device_id: &str,
        override_secret: Option<String>,
    ) -> Result<ResolvedTargetSettings, AppError> {
        let device = if device_id.is_empty() {
            None
        } else {
            DeviceRepo::get_optional(&self.pool, device_id).await?
        };

        let secret = override_secret
            .or_else(|| {
                device
                    .as_ref()
                    .map(|d| d.webhook_secret.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| self.config.whatsapp_webhook_secret.clone());

        let custom_headers = if let Some(dev) = &device {
            let trimmed = dev.webhook_headers.trim();
            if trimmed.is_empty() || trimmed == "{}" {
                Vec::new()
            } else {
                let map: HashMap<String, String> = serde_json::from_str(trimmed).unwrap_or_default();
                validate_webhook_headers(&map)?
            }
        } else {
            Vec::new()
        };

        let insecure_skip_verify = device
            .as_ref()
            .is_some_and(|d| d.webhook_insecure_skip_verify);

        Ok(ResolvedTargetSettings {
            secret,
            custom_headers,
            insecure_skip_verify,
        })
    }
}

/// Compute exponential backoff `base * 4^(attempt - 1)` with ±20% jitter.
/// With `base = 1s`, nominal sequence is `1s, 4s, 16s, 64s, 256s`.
pub fn compute_retry_backoff(attempt_just_failed: i64, base: Duration) -> Duration {
    if base.is_zero() {
        return Duration::ZERO;
    }
    let shift = (attempt_just_failed.max(1) - 1).min(8) as u32;
    let multiplier = 4u64.saturating_pow(shift);
    let nominal_ms = (base.as_millis() as u64).saturating_mul(multiplier);
    let jitter_span = nominal_ms / 5; // 20%

    let jittered_ms = if jitter_span > 0 {
        let range = (jitter_span as u128) * 2 + 1;
        let offset = (Uuid::new_v4().as_u128() % range) as u64;
        nominal_ms
            .saturating_sub(jitter_span)
            .saturating_add(offset)
    } else {
        nominal_ms
    };

    Duration::from_millis(jittered_ms.max(1))
}

async fn read_bounded_response_body(resp: &mut reqwest::Response) -> String {
    let max_read = MAX_WEBHOOK_RESPONSE_BODY_BYTES * 2;
    let mut buf = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        let remaining = max_read.saturating_sub(buf.len());
        if remaining == 0 {
            break;
        }
        let take = chunk.len().min(remaining);
        buf.extend_from_slice(&chunk[..take]);
        if buf.len() >= max_read {
            break;
        }
    }
    String::from_utf8_lossy(&buf).into_owned()
}
