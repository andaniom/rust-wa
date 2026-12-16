use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use rust_wa_core::config::Config;
use rust_wa_core::db::blasts::BlastRepo;
use rust_wa_core::db::chats::{ChatRepo, UpsertChatParams};
use rust_wa_core::db::devices::{CreateDeviceParams, DeviceRepo, UpdateDeviceWebhookParams};
use rust_wa_core::db::messages::{
    MessageRepo, RecordEditParams, UpsertMessageParams, UpsertReactionParams,
};
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::domain::{
    BackendEvent, CreateDeviceRequest, DeviceInfoResponse, DeviceRecord, DeviceStatusSnapshot,
    DeviceWebhookConfigResponse, QrLoginResponse, UpdateDeviceWebhookRequest, compute_sender_ref,
    validate_device_id,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::{validate_outbound_url, validate_webhook_headers};
use rust_wa_core::traits::{DeviceClient, WhatsAppBackend};
use sqlx::SqlitePool;
use tokio::sync::{RwLock, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

struct DeviceSlot {
    slot_id: u64,
    client: Arc<dyn DeviceClient>,
    bridge_handle: JoinHandle<()>,
}

struct DeviceManagerInner {
    pool: SqlitePool,
    config: Arc<Config>,
    backend: Arc<dyn WhatsAppBackend>,
    slots: RwLock<HashMap<String, DeviceSlot>>,
    next_slot_id: AtomicU64,
    central_event_tx: broadcast::Sender<BackendEvent>,
    remote_logout_tx: mpsc::UnboundedSender<(String, u64)>,
}

/// Manages the lifecycle, routing, SQLite persistence, and event fanout for all
/// registered WhatsApp device sessions.
#[derive(Clone)]
pub struct DeviceManager {
    inner: Arc<DeviceManagerInner>,
}

impl DeviceManager {
    pub fn new(pool: SqlitePool, config: Arc<Config>, backend: Arc<dyn WhatsAppBackend>) -> Self {
        let (central_event_tx, _) = broadcast::channel(2048);
        let (remote_logout_tx, mut remote_logout_rx) = mpsc::unbounded_channel::<(String, u64)>();
        let inner = Arc::new(DeviceManagerInner {
            pool,
            config,
            backend,
            slots: RwLock::new(HashMap::new()),
            next_slot_id: AtomicU64::new(1),
            central_event_tx,
            remote_logout_tx,
        });
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let weak = Arc::downgrade(&inner);
            handle.spawn(async move {
                while let Some((device_id, slot_id)) = remote_logout_rx.recv().await {
                    let Some(mgr_inner) = weak.upgrade() else {
                        break;
                    };
                    let mgr = DeviceManager { inner: mgr_inner };
                    mgr.handle_remote_logged_out(&device_id, slot_id).await;
                }
            });
        }
        Self { inner }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.inner.pool
    }

    pub fn config(&self) -> &Config {
        &self.inner.config
    }

    pub fn backend(&self) -> &Arc<dyn WhatsAppBackend> {
        &self.inner.backend
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<BackendEvent> {
        self.inner.central_event_tx.subscribe()
    }

    pub fn event_sender(&self) -> broadcast::Sender<BackendEvent> {
        self.inner.central_event_tx.clone()
    }

    pub fn session_db_path(&self, device_id: &str) -> PathBuf {
        self.inner
            .config
            .sessions_dir()
            .join(format!("{device_id}.db"))
    }

    /// Boot all devices stored in SQLite, spawning their protocol clients and event bridges,
    /// and automatically reconnecting any already-paired devices.
    pub async fn boot(&self) -> Result<(), AppError> {
        std::fs::create_dir_all(self.inner.config.sessions_dir())?;
        let records = DeviceRepo::list(&self.inner.pool).await?;
        for record in records {
            let client = self.spawn_slot(&record.device_id).await?;
            if !record.jid.is_empty()
                && let Err(e) = client.reconnect().await
            {
                warn!(
                    device_id = %record.device_id,
                    error = %e,
                    "auto-reconnect on boot failed"
                );
            }
        }
        info!("DeviceManager booted");
        Ok(())
    }

    async fn spawn_slot(&self, device_id: &str) -> Result<Arc<dyn DeviceClient>, AppError> {
        std::fs::create_dir_all(self.inner.config.sessions_dir())?;
        let session_path = self.session_db_path(device_id);
        let (tx, rx) = broadcast::channel(1024);
        let client = self
            .inner
            .backend
            .create_device_client(device_id, &session_path, tx)
            .await?;

        let slot_id = self.inner.next_slot_id.fetch_add(1, Ordering::Relaxed);
        let (ready_tx, ready_rx) = oneshot::channel();
        let bridge_handle = spawn_event_bridge(
            device_id.to_string(),
            slot_id,
            ready_rx,
            rx,
            Arc::downgrade(&self.inner),
            self.inner.pool.clone(),
            self.inner.central_event_tx.clone(),
            self.inner.remote_logout_tx.clone(),
        );

        let previous = {
            let mut guard = self.inner.slots.write().await;
            guard.insert(
                device_id.to_string(),
                DeviceSlot {
                    slot_id,
                    client: Arc::clone(&client),
                    bridge_handle,
                },
            )
        };
        let _ = ready_tx.send(());

        if let Some(old_slot) = previous {
            teardown_slot(old_slot).await;
        }

        Ok(client)
    }

    async fn handle_remote_logged_out(&self, device_id: &str, expected_slot_id: u64) {
        let slot = {
            let mut guard = self.inner.slots.write().await;
            if guard
                .get(device_id)
                .is_some_and(|s| s.slot_id == expected_slot_id)
            {
                guard.remove(device_id)
            } else {
                None
            }
        };
        let Some(slot) = slot else {
            return;
        };
        teardown_slot(slot).await;
        if let Err(err) = remove_session_sqlite_files(&self.session_db_path(device_id)).await {
            warn!(
                device_id = %device_id,
                error = %err,
                "failed to remove session files after remote logout"
            );
        }
        if DeviceRepo::get_optional(&self.inner.pool, device_id)
            .await
            .ok()
            .flatten()
            .is_some()
            && let Err(err) = self.spawn_slot(device_id).await
        {
            warn!(
                device_id = %device_id,
                error = %err,
                "failed to respawn clean slot after remote logout"
            );
        }
    }

    pub async fn create_device(
        &self,
        req: CreateDeviceRequest,
    ) -> Result<DeviceInfoResponse, AppError> {
        if req.proxy_url.as_deref().is_some_and(|p| !p.trim().is_empty()) {
            return Err(AppError::InvalidRequest(
                "proxy_url is not supported; configure network/system proxy externally"
                    .to_string(),
            ));
        }

        let device_id = match req.device_id.as_deref().map(str::trim) {
            Some(id) if !id.is_empty() => {
                validate_device_id(id)?;
                id.to_string()
            }
            _ => Uuid::new_v4().to_string(),
        };

        if DeviceRepo::get_optional(&self.inner.pool, &device_id)
            .await?
            .is_some()
        {
            return Err(AppError::InvalidRequest(format!(
                "device '{device_id}' already exists"
            )));
        }

        let webhook_url = match req.webhook_url.as_deref().map(str::trim) {
            Some(url) if !url.is_empty() => {
                let _ = validate_outbound_url(url, self.inner.config.allow_private_urls).await?;
                Some(url.to_string())
            }
            _ => None,
        };

        let webhook_secret = req
            .webhook_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let webhook_events = match req.webhook_events {
            Some(events) => serde_json::to_string(&events)
                .map_err(|e| AppError::InvalidRequest(format!("invalid webhook_events: {e}")))?,
            None => "[]".to_string(),
        };

        let webhook_headers = match req.webhook_headers {
            Some(headers) => {
                let validated = validate_webhook_headers(&headers)?;
                let map: HashMap<String, String> = validated.into_iter().collect();
                serde_json::to_string(&map).map_err(|e| {
                    AppError::InvalidRequest(format!("invalid webhook_headers: {e}"))
                })?
            }
            None => "{}".to_string(),
        };

        let record = DeviceRepo::create(
            &self.inner.pool,
            CreateDeviceParams {
                device_id: device_id.clone(),
                display_name: req.display_name.unwrap_or_default().trim().to_string(),
                webhook_url,
                webhook_secret: webhook_secret.unwrap_or_default(),
                webhook_events,
                webhook_headers,
                webhook_insecure_skip_verify: req.webhook_insecure_skip_verify.unwrap_or(false),
            },
        )
        .await?;

        let client = match self.spawn_slot(&record.device_id).await {
            Ok(c) => c,
            Err(err) => {
                let _ = DeviceRepo::delete(&self.inner.pool, &record.device_id).await;
                return Err(err);
            }
        };

        let snapshot = client.status().await;
        Ok(build_device_info_response(&record, &snapshot))
    }

    pub async fn list_devices(&self) -> Result<Vec<DeviceInfoResponse>, AppError> {
        let records = DeviceRepo::list(&self.inner.pool).await?;
        let clients: HashMap<String, Arc<dyn DeviceClient>> = {
            let guard = self.inner.slots.read().await;
            guard
                .iter()
                .map(|(k, slot)| (k.clone(), Arc::clone(&slot.client)))
                .collect()
        };

        let mut out = Vec::with_capacity(records.len());
        for record in records {
            let snapshot = if let Some(client) = clients.get(&record.device_id) {
                client.status().await
            } else {
                fallback_snapshot(&record)
            };
            out.push(build_device_info_response(&record, &snapshot));
        }
        Ok(out)
    }

    pub async fn get_device(&self, device_id: &str) -> Result<DeviceInfoResponse, AppError> {
        validate_device_id(device_id)?;
        let record = DeviceRepo::get(&self.inner.pool, device_id).await?;
        let client = {
            let guard = self.inner.slots.read().await;
            guard.get(device_id).map(|s| Arc::clone(&s.client))
        };
        let snapshot = match client {
            Some(c) => c.status().await,
            None => fallback_snapshot(&record),
        };
        Ok(build_device_info_response(&record, &snapshot))
    }

    pub async fn get_client(&self, device_id: &str) -> Result<Arc<dyn DeviceClient>, AppError> {
        validate_device_id(device_id)?;
        let _ = DeviceRepo::get(&self.inner.pool, device_id).await?;
        let guard = self.inner.slots.read().await;
        guard
            .get(device_id)
            .map(|s| Arc::clone(&s.client))
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))
    }

    /// Resolve a device client using explicit device_id or single-device convenience fallback.
    pub async fn resolve_device(
        &self,
        candidate_device_id: Option<&str>,
    ) -> Result<Arc<dyn DeviceClient>, AppError> {
        let (_, client) = self.resolve_device_with_record(candidate_device_id).await?;
        Ok(client)
    }

    /// Resolve both the DB record and live `DeviceClient` using explicit `device_id`
    /// or single-device fallback when exactly one device exists.
    pub async fn resolve_device_with_record(
        &self,
        candidate_device_id: Option<&str>,
    ) -> Result<(DeviceRecord, Arc<dyn DeviceClient>), AppError> {
        let trimmed = candidate_device_id.map(str::trim).filter(|s| !s.is_empty());
        if let Some(device_id) = trimmed {
            validate_device_id(device_id)?;
            let record = DeviceRepo::get(&self.inner.pool, device_id).await?;
            let client = {
                let guard = self.inner.slots.read().await;
                guard.get(device_id).map(|s| Arc::clone(&s.client))
            }
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))?;
            return Ok((record, client));
        }

        let records = DeviceRepo::list(&self.inner.pool).await?;
        if records.len() == 1 {
            let record = records.into_iter().next().expect("len == 1");
            let client = {
                let guard = self.inner.slots.read().await;
                guard.get(&record.device_id).map(|s| Arc::clone(&s.client))
            }
            .ok_or_else(|| AppError::DeviceNotFound(record.device_id.clone()))?;
            return Ok((record, client));
        }

        Err(AppError::DeviceIdRequired)
    }

    pub async fn login_qr(&self, device_id: &str) -> Result<QrLoginResponse, AppError> {
        let client = self.get_client(device_id).await?;
        client.login_qr().await
    }

    pub async fn login_with_code(&self, device_id: &str, phone: &str) -> Result<String, AppError> {
        let client = self.get_client(device_id).await?;
        client.login_with_code(phone).await
    }

    pub async fn reconnect_device(
        &self,
        device_id: &str,
    ) -> Result<DeviceStatusSnapshot, AppError> {
        let client = self.get_client(device_id).await?;
        client.reconnect().await?;
        Ok(client.status().await)
    }

    pub async fn status(&self, device_id: &str) -> Result<DeviceStatusSnapshot, AppError> {
        let client = self.get_client(device_id).await?;
        Ok(client.status().await)
    }

    pub async fn get_webhook_config(
        &self,
        device_id: &str,
    ) -> Result<DeviceWebhookConfigResponse, AppError> {
        validate_device_id(device_id)?;
        let record = DeviceRepo::get(&self.inner.pool, device_id).await?;
        Ok(build_webhook_config_response(&record))
    }

    pub async fn update_webhook_config(
        &self,
        device_id: &str,
        req: UpdateDeviceWebhookRequest,
    ) -> Result<DeviceWebhookConfigResponse, AppError> {
        validate_device_id(device_id)?;
        let _ = DeviceRepo::get(&self.inner.pool, device_id).await?;

        let webhook_url = match req.webhook_url {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    Some(None)
                } else {
                    let _ = validate_outbound_url(trimmed, self.inner.config.allow_private_urls).await?;
                    Some(Some(trimmed.to_string()))
                }
            }
            None => None,
        };

        let webhook_events = match req.webhook_events {
            Some(events) => Some(
                serde_json::to_string(&events).map_err(|e| {
                    AppError::InvalidRequest(format!("invalid webhook_events: {e}"))
                })?,
            ),
            None => None,
        };

        let webhook_headers = match req.webhook_headers {
            Some(headers) => {
                let validated = validate_webhook_headers(&headers)?;
                let map: HashMap<String, String> = validated.into_iter().collect();
                Some(serde_json::to_string(&map).map_err(|e| {
                    AppError::InvalidRequest(format!("invalid webhook_headers: {e}"))
                })?)
            }
            None => None,
        };

        let updated = DeviceRepo::update_webhook(
            &self.inner.pool,
            device_id,
            UpdateDeviceWebhookParams {
                webhook_url,
                webhook_secret: req.webhook_secret.map(|s| s.trim().to_string()),
                webhook_events,
                webhook_headers,
                webhook_insecure_skip_verify: req.webhook_insecure_skip_verify,
            },
        )
        .await?;

        Ok(build_webhook_config_response(&updated))
    }

    /// Ordered logout teardown:
    /// cancel blasts & schedules -> logout -> shutdown -> wait for handle release ->
    /// delete `<sessions>/<device_id>.db*` -> clear session data & identity -> respawn unauthenticated slot.
    pub async fn logout_device(&self, device_id: &str) -> Result<(), AppError> {
        validate_device_id(device_id)?;
        let _ = DeviceRepo::get(&self.inner.pool, device_id).await?;

        BlastRepo::cancel_for_device(&self.inner.pool, device_id).await?;
        ScheduleRepo::cancel_for_device(&self.inner.pool, device_id).await?;

        let slot = {
            let mut guard = self.inner.slots.write().await;
            guard.remove(device_id)
        };

        if let Some(slot) = slot {
            if let Err(err) = slot.client.logout().await {
                debug!(device_id = %device_id, error = %err, "logout returned error during teardown; continuing");
            }
            teardown_slot(slot).await;
        }

        remove_session_sqlite_files(&self.session_db_path(device_id)).await?;
        DeviceRepo::clear_device_session_data(&self.inner.pool, device_id).await?;
        self.spawn_slot(device_id).await?;
        Ok(())
    }

    /// Ordered delete teardown:
    /// cancel blasts & schedules -> logout -> shutdown -> wait for handle release ->
    /// delete `<sessions>/<device_id>.db*` -> delete `devices` row.
    pub async fn delete_device(&self, device_id: &str) -> Result<(), AppError> {
        validate_device_id(device_id)?;
        let _ = DeviceRepo::get(&self.inner.pool, device_id).await?;

        BlastRepo::cancel_for_device(&self.inner.pool, device_id).await?;
        ScheduleRepo::cancel_for_device(&self.inner.pool, device_id).await?;

        let slot = {
            let mut guard = self.inner.slots.write().await;
            guard.remove(device_id)
        };

        if let Some(slot) = slot {
            if let Err(err) = slot.client.logout().await {
                debug!(device_id = %device_id, error = %err, "logout returned error during device deletion; continuing");
            }
            teardown_slot(slot).await;
        }

        remove_session_sqlite_files(&self.session_db_path(device_id)).await?;
        let deleted = DeviceRepo::delete(&self.inner.pool, device_id).await?;
        if !deleted {
            return Err(AppError::DeviceNotFound(device_id.to_string()));
        }
        Ok(())
    }

    /// Gracefully shut down all active device clients (used on server exit).
    pub async fn shutdown_all(&self) {
        let slots: Vec<(String, DeviceSlot)> = {
            let mut guard = self.inner.slots.write().await;
            guard.drain().collect()
        };
        for (device_id, slot) in slots {
            debug!(device_id = %device_id, "shutting down device client");
            teardown_slot(slot).await;
        }
    }

    /// Persist an outgoing message + chat row (helper for M3/M4 send handlers).
    pub async fn record_outgoing_message(
        &self,
        params: UpsertMessageParams,
        chat_name: Option<String>,
    ) -> Result<(), AppError> {
        ChatRepo::upsert(
            &self.inner.pool,
            UpsertChatParams {
                jid: params.chat_jid.clone(),
                device_id: params.device_id.clone(),
                name: chat_name,
                last_message_time: params.timestamp.clone(),
                unread_delta: 0,
            },
        )
        .await?;
        MessageRepo::upsert(&self.inner.pool, params).await
    }
}

async fn teardown_slot(slot: DeviceSlot) {
    let DeviceSlot {
        slot_id: _,
        client,
        bridge_handle,
    } = slot;

    if let Err(err) = client.shutdown().await {
        warn!(error = %err, "device client shutdown returned error");
    }
    drop(client);
    bridge_handle.abort();
    let _ = bridge_handle.await;
}

async fn remove_session_sqlite_files(db_path: &Path) -> Result<(), AppError> {
    let base = db_path.to_string_lossy();
    let candidates = [
        db_path.to_path_buf(),
        PathBuf::from(format!("{base}-wal")),
        PathBuf::from(format!("{base}-shm")),
    ];

    for path in candidates {
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(AppError::Internal(format!(
                    "failed to remove session file {}: {e}",
                    path.display()
                )));
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn spawn_event_bridge(
    device_id: String,
    slot_id: u64,
    ready_rx: oneshot::Receiver<()>,
    mut rx: broadcast::Receiver<BackendEvent>,
    manager_inner: Weak<DeviceManagerInner>,
    pool: SqlitePool,
    central_tx: broadcast::Sender<BackendEvent>,
    remote_logout_tx: mpsc::UnboundedSender<(String, u64)>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let _ = ready_rx.await;
        loop {
            match rx.recv().await {
                Ok(event) => {
                    let is_logged_out = matches!(&event, BackendEvent::DeviceLoggedOut { .. });
                    let is_current_slot = match manager_inner.upgrade() {
                        Some(inner) => inner
                            .slots
                            .read()
                            .await
                            .get(&device_id)
                            .is_some_and(|s| s.slot_id == slot_id),
                        None => false,
                    };
                    if !is_current_slot {
                        let _ = central_tx.send(event);
                        continue;
                    }
                    if let Err(err) = persist_event_side_effects(&pool, &event).await {
                        error!(
                            device_id = %device_id,
                            error = %err,
                            "failed to persist backend event side effects"
                        );
                    }
                    let _ = central_tx.send(event);
                    if is_logged_out {
                        let _ = remote_logout_tx.send((device_id.clone(), slot_id));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    warn!(
                        device_id = %device_id,
                        skipped = skipped,
                        "device event bridge lagged behind"
                    );
                }
                Err(broadcast::error::RecvError::Closed) => {
                    debug!(device_id = %device_id, "device event bridge channel closed");
                    break;
                }
            }
        }
    })
}

async fn persist_event_side_effects(
    pool: &SqlitePool,
    event: &BackendEvent,
) -> Result<(), AppError> {
    match event {
        BackendEvent::DevicePaired {
            device_id,
            device_jid,
            ad_jid,
            push_name,
            ..
        } => {
            DeviceRepo::update_identity(pool, device_id, device_jid, ad_jid, push_name).await?;
        }
        BackendEvent::DeviceLoggedOut { device_id, .. } => {
            BlastRepo::cancel_for_device(pool, device_id).await?;
            ScheduleRepo::cancel_for_device(pool, device_id).await?;
            DeviceRepo::clear_device_session_data(pool, device_id).await?;
        }
        BackendEvent::Message(payload) => {
            let context_metadata = if payload.context_metadata.is_null() {
                String::new()
            } else {
                payload.context_metadata.to_string()
            };

            let inserted = MessageRepo::upsert_returning_inserted(
                pool,
                UpsertMessageParams {
                    id: payload.id.clone(),
                    chat_jid: payload.chat_id.clone(),
                    device_id: payload.device_id.clone(),
                    sender: payload.from.clone(),
                    sender_name: payload.from_name.clone(),
                    content: payload.body.clone(),
                    timestamp: payload.timestamp.clone(),
                    is_from_me: payload.is_from_me,
                    media_type: payload.media_type.clone(),
                    filename: payload.filename.clone(),
                    mime_type: payload.mime_type.clone(),
                    url: payload.url.clone(),
                    direct_path: payload.direct_path.clone(),
                    media_key: payload.media_key.clone(),
                    file_sha256: payload.file_sha256.clone(),
                    file_enc_sha256: payload.file_enc_sha256.clone(),
                    file_length: payload.file_length,
                    context_metadata,
                },
            )
            .await?;

            let chat_name = if !payload.from_name.is_empty()
                && !payload.is_from_me
                && payload.chat_id == payload.from
            {
                Some(payload.from_name.clone())
            } else {
                None
            };

            ChatRepo::upsert(
                pool,
                UpsertChatParams {
                    jid: payload.chat_id.clone(),
                    device_id: payload.device_id.clone(),
                    name: chat_name,
                    last_message_time: payload.timestamp.clone(),
                    unread_delta: if !payload.is_from_me && inserted {
                        1
                    } else {
                        0
                    },
                },
            )
            .await?;
        }
        BackendEvent::MessageReaction {
            device_id,
            chat_id,
            message_id,
            from,
            emoji,
            is_from_me,
            timestamp,
            ..
        } => {
            MessageRepo::upsert_reaction(
                pool,
                UpsertReactionParams {
                    device_id: device_id.clone(),
                    chat_jid: chat_id.clone(),
                    message_id: message_id.clone(),
                    reactor_jid: from.clone(),
                    emoji: emoji.clone(),
                    is_from_me: *is_from_me,
                    reaction_timestamp: timestamp.clone(),
                },
            )
            .await?;
        }
        BackendEvent::MessageRevoked {
            device_id,
            chat_id,
            message_id,
            ..
        } => {
            MessageRepo::mark_revoked(pool, device_id, chat_id, message_id).await?;
        }
        BackendEvent::MessageDeleted {
            device_id,
            chat_id,
            message_id,
            ..
        } => {
            MessageRepo::delete_message(pool, device_id, chat_id, message_id).await?;
        }
        BackendEvent::MessageEdited {
            device_id,
            chat_id,
            original_message_id,
            edit_event_id,
            from,
            new_body,
            timestamp,
            ..
        } => {
            MessageRepo::record_edit(
                pool,
                RecordEditParams {
                    device_id: device_id.clone(),
                    chat_jid: chat_id.clone(),
                    original_message_id: original_message_id.clone(),
                    edit_event_id: edit_event_id.clone(),
                    editor: from.clone(),
                    new_content: new_body.clone(),
                    edited_at: timestamp.clone(),
                },
            )
            .await?;
        }
        _ => {}
    }

    Ok(())
}

fn fallback_snapshot(record: &DeviceRecord) -> DeviceStatusSnapshot {
    DeviceStatusSnapshot {
        device_id: record.device_id.clone(),
        is_connected: false,
        is_logged_in: !record.jid.is_empty(),
        jid: record.jid.clone(),
        ad_jid: record.ad_jid.clone(),
        push_name: record.push_name.clone(),
    }
}

fn build_device_info_response(
    record: &DeviceRecord,
    snapshot: &DeviceStatusSnapshot,
) -> DeviceInfoResponse {
    let jid = if !snapshot.jid.is_empty() {
        snapshot.jid.clone()
    } else {
        record.jid.clone()
    };
    let ad_jid = if !snapshot.ad_jid.is_empty() {
        snapshot.ad_jid.clone()
    } else {
        record.ad_jid.clone()
    };
    let push_name = if !snapshot.push_name.is_empty() {
        snapshot.push_name.clone()
    } else {
        record.push_name.clone()
    };

    let sender_ref = if jid.is_empty() {
        None
    } else {
        Some(compute_sender_ref(&record.device_id, &record.created_at, &jid))
    };

    DeviceInfoResponse {
        device_id: record.device_id.clone(),
        display_name: record.display_name.clone(),
        jid,
        ad_jid,
        push_name,
        is_connected: snapshot.is_connected,
        is_logged_in: snapshot.is_logged_in,
        webhook_url: record.webhook_url.clone(),
        webhook_secret_set: !record.webhook_secret.is_empty(),
        sender_ref,
        created_at: record.created_at.clone(),
        updated_at: record.updated_at.clone(),
    }
}

fn build_webhook_config_response(record: &DeviceRecord) -> DeviceWebhookConfigResponse {
    let webhook_events: Vec<String> =
        serde_json::from_str(&record.webhook_events).unwrap_or_default();
    let headers_map: HashMap<String, String> =
        serde_json::from_str(&record.webhook_headers).unwrap_or_default();
    let mut webhook_header_names: Vec<String> = headers_map.keys().cloned().collect();
    webhook_header_names.sort();

    DeviceWebhookConfigResponse {
        device_id: record.device_id.clone(),
        webhook_url: record.webhook_url.clone(),
        webhook_secret_set: !record.webhook_secret.is_empty(),
        webhook_events,
        webhook_headers_set: !webhook_header_names.is_empty(),
        webhook_header_names,
        webhook_insecure_skip_verify: record.webhook_insecure_skip_verify,
    }
}
