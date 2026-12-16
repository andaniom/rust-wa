use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use bytes::Bytes;
use chrono::{SecondsFormat, Utc};
use rust_wa_core::config::Config;
use rust_wa_core::db::blasts::{BlastRepo, RecipientFinishOutcome};
use rust_wa_core::db::messages::UpsertMessageParams;
use rust_wa_core::db::pool::now_rfc3339;
use rust_wa_core::domain::{
    BlastMessageType, BlastRecord, MediaKind, SendMediaCmd, SendMessageOutcome, SendTextCmd,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_whatsapp::DeviceManager;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BlastAsset {
    #[serde(default)]
    pub data_base64: Option<String>,
    #[serde(default)]
    pub media_url: Option<String>,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub filename: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BlastWorkerConfig {
    pub poll_interval: Duration,
    pub enable_jitter: bool,
}

impl Default for BlastWorkerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(1),
            enable_jitter: true,
        }
    }
}

/// Rate-limited, single-flight-per-account CSV Blast campaign worker.
#[derive(Clone)]
pub struct BlastWorker {
    pool: sqlx::SqlitePool,
    config: Arc<Config>,
    device_manager: DeviceManager,
    worker_config: BlastWorkerConfig,
    media_cache: Arc<Mutex<HashMap<String, (String, Bytes)>>>,
}

impl BlastWorker {
    pub fn new(
        pool: sqlx::SqlitePool,
        config: Arc<Config>,
        device_manager: DeviceManager,
    ) -> Self {
        Self::with_config(pool, config, device_manager, BlastWorkerConfig::default())
    }

    pub fn with_config(
        pool: sqlx::SqlitePool,
        config: Arc<Config>,
        device_manager: DeviceManager,
        worker_config: BlastWorkerConfig,
    ) -> Self {
        Self {
            pool,
            config,
            device_manager,
            worker_config,
            media_cache: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Startup recovery: transition interrupted `sending` recipient rows to `unknown`
    /// and reconcile blast counters/status so duplicate sends never occur across restarts.
    pub async fn recover_on_startup(&self) -> Result<u64, AppError> {
        BlastRepo::recover_interrupted_on_startup(&self.pool).await
    }

    /// Spawn the background blast execution loop.
    pub fn spawn(&self) -> (JoinHandle<()>, watch::Sender<bool>) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let worker = self.clone();
        let handle = tokio::spawn(async move {
            worker.run(shutdown_rx).await;
        });
        (handle, shutdown_tx)
    }

    /// Run startup recovery and then poll due blast recipients until shutdown.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        match self.recover_on_startup().await {
            Ok(recovered) if recovered > 0 => {
                warn!(
                    recovered_recipients = recovered,
                    "BlastWorker recovered interrupted sending recipients to unknown"
                );
            }
            Ok(_) => {}
            Err(err) => {
                error!(error = %err, "BlastWorker startup recovery failed");
            }
        }

        info!("BlastWorker started");

        let mut ticker = tokio::time::interval(self.worker_config.poll_interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        info!("BlastWorker shutting down");
                        break;
                    }
                }
                _ = ticker.tick() => {
                    loop {
                        if *shutdown.borrow() {
                            return;
                        }
                        match self.step().await {
                            Ok(true) => continue,
                            Ok(false) => break,
                            Err(err) => {
                                warn!(error = %err, "BlastWorker step failed");
                                break;
                            }
                        }
                    }
                }
            }
        }
    }

    /// Claim and execute at most one due blast recipient.
    /// Returns `Ok(true)` if a recipient was processed, `Ok(false)` if none were due.
    pub async fn step(&self) -> Result<bool, AppError> {
        let now = now_rfc3339();
        let Some(claimed) = BlastRepo::claim_next_due(&self.pool, &now).await? else {
            return Ok(false);
        };

        let blast = &claimed.blast;
        let recipient = &claimed.recipient;
        let target_jid = recipient
            .resolved_jid
            .as_deref()
            .unwrap_or(&recipient.phone)
            .to_string();

        let outcome = match self.dispatch_recipient(blast, &target_jid, &recipient.message).await {
            Ok((mut send_outcome, own_jid, own_push_name, media_type, filename, mime_type, file_length)) => {
                let (url, direct_path, media_key, file_sha256, file_enc_sha256, file_length) =
                    match send_outcome.media.take() {
                        Some(m) => (
                            m.url,
                            m.direct_path,
                            (!m.media_key.is_empty()).then_some(m.media_key),
                            (!m.file_sha256.is_empty()).then_some(m.file_sha256),
                            (!m.file_enc_sha256.is_empty()).then_some(m.file_enc_sha256),
                            if m.file_length > 0 {
                                m.file_length
                            } else {
                                file_length
                            },
                        ),
                        None => (String::new(), String::new(), None, None, None, file_length),
                    };

                if let Err(err) = self
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: send_outcome.message_id.clone(),
                            chat_jid: send_outcome.chat_jid.clone(),
                            device_id: blast.device_id.clone(),
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: recipient.message.clone(),
                            timestamp: send_outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type,
                            filename,
                            mime_type,
                            url,
                            direct_path,
                            media_key,
                            file_sha256,
                            file_enc_sha256,
                            file_length,
                            context_metadata: String::new(),
                        },
                        None,
                    )
                    .await
                {
                    warn!(
                        blast_id = %blast.id,
                        row_num = recipient.row_num,
                        error = %err,
                        "failed to persist outgoing blast message to SQLite"
                    );
                }

                RecipientFinishOutcome::Sent {
                    message_id: send_outcome.message_id,
                    sent_at: send_outcome.timestamp,
                }
            }
            Err(err) => {
                debug!(
                    blast_id = %blast.id,
                    row_num = recipient.row_num,
                    error = %err,
                    "blast recipient delivery failed"
                );
                RecipientFinishOutcome::Failed {
                    error: err.to_string(),
                }
            }
        };

        let cooldown_dur = compute_blast_cooldown_duration(
            blast.interval_seconds,
            self.worker_config.enable_jitter,
        );
        let cooldown_secs = ((cooldown_dur.as_millis() as i64) + 500) / 1000;
        let cooldown_until = (Utc::now() + chrono::Duration::seconds(cooldown_secs.max(1)))
            .to_rfc3339_opts(SecondsFormat::Secs, true);

        let updated = BlastRepo::finish_recipient(
            &self.pool,
            &blast.id,
            recipient.row_num,
            &blast.account,
            outcome,
            &cooldown_until,
        )
        .await?;

        if matches!(
            updated.status.as_str(),
            "completed" | "failed" | "cancelled"
        ) {
            self.media_cache.lock().await.remove(&blast.id);
        }

        Ok(true)
    }

    async fn dispatch_recipient(
        &self,
        blast: &BlastRecord,
        target_jid: &str,
        rendered_message: &str,
    ) -> Result<(SendMessageOutcome, String, String, String, String, String, i64), AppError> {
        let client = self.device_manager.get_client(&blast.device_id).await?;
        let snap = client.status().await;

        let msg_type = BlastMessageType::parse(&blast.message_type).ok_or_else(|| {
            AppError::InvalidRequest(format!("unsupported blast message_type '{}'", blast.message_type))
        })?;

        match msg_type {
            BlastMessageType::Text => {
                let outcome = client
                    .send_text(SendTextCmd {
                        phone: target_jid.to_string(),
                        message: rendered_message.to_string(),
                        reply_message_id: None,
                        mentions: Vec::new(),
                        is_forwarded: false,
                        duration_secs: None,
                        message_id: None,
                    })
                    .await?;
                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    String::new(),
                    String::new(),
                    String::new(),
                    0,
                ))
            }
            BlastMessageType::Image | BlastMessageType::Video | BlastMessageType::File => {
                let asset: BlastAsset = if blast.asset_json.trim().is_empty() {
                    return Err(AppError::InvalidRequest(
                        "media blast requires asset_json payload".to_string(),
                    ));
                } else {
                    serde_json::from_str(&blast.asset_json)?
                };

                let kind = match msg_type {
                    BlastMessageType::Image => MediaKind::Image,
                    BlastMessageType::Video => MediaKind::Video,
                    BlastMessageType::File => MediaKind::File,
                    BlastMessageType::Text => unreachable!(),
                };

                let bytes = self.resolve_blast_asset_bytes(&blast.id, &asset).await?;

                let file_len = bytes.len() as i64;
                let mime_type = if asset.mime_type.trim().is_empty() {
                    default_mime_for_kind(kind).to_string()
                } else {
                    asset.mime_type.clone()
                };
                let filename = asset.filename.clone().unwrap_or_default();
                let caption = if rendered_message.is_empty() {
                    None
                } else {
                    Some(rendered_message.to_string())
                };

                let outcome = client
                    .send_media(SendMediaCmd {
                        phone: target_jid.to_string(),
                        kind,
                        data: bytes,
                        filename: asset.filename,
                        mime_type: mime_type.clone(),
                        caption,
                        reply_message_id: None,
                        view_once: false,
                        compress: true,
                        ptt: false,
                        is_forwarded: false,
                        duration_secs: None,
                        media_duration_secs: None,
                        reused_upload: None,
                        message_id: None,
                    })
                    .await?;

                Ok((
                    outcome,
                    snap.jid,
                    snap.push_name,
                    kind.as_str().to_string(),
                    filename,
                    mime_type,
                    file_len,
                ))
            }
        }
    }

    async fn resolve_blast_asset_bytes(
        &self,
        blast_id: &str,
        asset: &BlastAsset,
    ) -> Result<Bytes, AppError> {
        if let Some(b64) = asset.data_base64.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return resolve_asset_bytes(
                Some(b64),
                None,
                self.config.max_file_size,
                self.config.allow_private_urls,
            )
            .await;
        }

        if let Some(url) = asset.media_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            {
                let cache = self.media_cache.lock().await;
                if let Some((cached_url, cached_bytes)) = cache.get(blast_id)
                    && cached_url == url
                {
                    return Ok(cached_bytes.clone());
                }
            }

            let downloaded = resolve_asset_bytes(
                None,
                Some(url),
                self.config.max_file_size,
                self.config.allow_private_urls,
            )
            .await?;

            let mut cache = self.media_cache.lock().await;
            if cache.len() >= 128 && !cache.contains_key(blast_id) {
                cache.clear();
            }
            cache.insert(blast_id.to_string(), (url.to_string(), downloaded.clone()));
            return Ok(downloaded);
        }

        Err(AppError::InvalidRequest(
            "media asset must specify data_base64 or media_url".to_string(),
        ))
    }

    pub async fn pause(&self, device_id: &str, blast_id: &str) -> Result<BlastRecord, AppError> {
        BlastRepo::pause(&self.pool, device_id, blast_id).await
    }

    pub async fn resume(&self, device_id: &str, blast_id: &str) -> Result<BlastRecord, AppError> {
        BlastRepo::resume(&self.pool, device_id, blast_id).await
    }

    pub async fn cancel(&self, device_id: &str, blast_id: &str) -> Result<BlastRecord, AppError> {
        let res = BlastRepo::cancel(&self.pool, device_id, blast_id).await?;
        self.media_cache.lock().await.remove(blast_id);
        Ok(res)
    }
}

/// Compute blast cooldown duration (`interval_seconds` clamped to `2..=60` plus
/// bounded random jitter `0..=min(2s, interval/4)`).
pub fn compute_blast_cooldown_duration(interval_seconds: i64, enable_jitter: bool) -> Duration {
    let clamped = interval_seconds.clamp(2, 60) as u64;
    let base_ms = clamped * 1000;
    if !enable_jitter {
        return Duration::from_millis(base_ms);
    }
    let max_jitter_ms = (base_ms / 4).min(2000);
    let jitter_ms = if max_jitter_ms > 0 {
        (Uuid::new_v4().as_u128() % (max_jitter_ms as u128 + 1)) as u64
    } else {
        0
    };
    Duration::from_millis(base_ms + jitter_ms)
}

pub(crate) async fn resolve_asset_bytes(
    data_base64: Option<&str>,
    media_url: Option<&str>,
    max_file_size: usize,
    allow_private_urls: bool,
) -> Result<bytes::Bytes, AppError> {
    if let Some(b64) = data_base64.map(str::trim).filter(|s| !s.is_empty()) {
        let stripped = b64
            .split_once(";base64,")
            .map(|(_, rest)| rest)
            .unwrap_or(b64);
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(stripped)
            .map_err(|e| AppError::InvalidRequest(format!("invalid base64 media data: {e}")))?;
        if decoded.len() > max_file_size {
            return Err(AppError::PayloadTooLarge(format!(
                "media payload exceeds max_file_size ({max_file_size} bytes)"
            )));
        }
        return Ok(bytes::Bytes::from(decoded));
    }

    if let Some(url) = media_url.map(str::trim).filter(|s| !s.is_empty()) {
        let validated = validate_outbound_url(url, allow_private_urls).await?;
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(&validated.host, &validated.resolved_addrs)
            .build()
            .map_err(|e| AppError::Internal(format!("failed to build media HTTP client: {e}")))?;

        let mut resp = client
            .get(validated.url)
            .send()
            .await
            .map_err(|e| AppError::InvalidRequest(format!("failed to fetch media URL: {e}")))?;

        if !resp.status().is_success() {
            return Err(AppError::InvalidRequest(format!(
                "remote media URL returned HTTP {}",
                resp.status().as_u16()
            )));
        }

        if let Some(len) = resp.content_length()
            && len as usize > max_file_size
        {
            return Err(AppError::PayloadTooLarge(format!(
                "remote media exceeds max_file_size ({max_file_size} bytes)"
            )));
        }

        let mut buf = Vec::new();
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| AppError::InvalidRequest(format!("failed reading remote media: {e}")))?
        {
            if buf.len() + chunk.len() > max_file_size {
                return Err(AppError::PayloadTooLarge(format!(
                    "remote media exceeds max_file_size ({max_file_size} bytes)"
                )));
            }
            buf.extend_from_slice(&chunk);
        }

        return Ok(bytes::Bytes::from(buf));
    }

    Err(AppError::InvalidRequest(
        "media asset must specify data_base64 or media_url".to_string(),
    ))
}

pub(crate) fn default_mime_for_kind(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image/jpeg",
        MediaKind::Video => "video/mp4",
        MediaKind::Audio => "audio/ogg; codecs=opus",
        MediaKind::File => "application/octet-stream",
        MediaKind::Sticker => "image/webp",
    }
}
