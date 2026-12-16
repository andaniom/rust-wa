use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use image::ImageEncoder as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use rust_wa_core::config::DEFAULT_MAX_FILE_SIZE;
use rust_wa_core::db::chats::{ChatRepo, UpsertChatParams};
use rust_wa_core::db::contacts::ContactRepo;
use rust_wa_core::db::messages::{MessageRepo, UpsertMessageParams, UpsertReactionParams};
use rust_wa_core::db::pool::{format_rfc3339_utc, now_rfc3339};
use rust_wa_core::domain::{
    AvatarResult, BackendEvent, BusinessProfileResult, ChatPresenceAction, ContactEntry,
    DeviceStatusSnapshot, DownloadedMedia, GroupInfoResult, GroupParticipant, JoinRequestEntry,
    MediaDownloadRef, MediaKind, MessageEventPayload, MessageTargetContext, NewsletterInfoResult,
    NewsletterMessageResult, ParticipantAction, ParticipantActionOutcome, PhoneCheckResult,
    PrivacySettingsResult, QrLoginResponse, SendContactCmd, SendInteractiveCmd, SendLinkCmd,
    SendLocationCmd, SendMediaCmd, SendMessageOutcome, SendPollCmd, SendTextCmd,
    UploadedMediaMetadata, UserInfoResult, normalize_jid, strip_ad_suffix,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_core::traits::{DeviceClient, WhatsAppBackend};
use sqlx::SqlitePool;
use tokio::sync::{Mutex, RwLock, Semaphore, broadcast};
use tokio::task::JoinSet;
use tracing::{debug, warn};
use uuid::Uuid;
use whatsapp_rust::bot::{Bot, BotHandle};
use whatsapp_rust::download::{DownloadLimits, DownloadParams, Downloadable, MediaType};
use whatsapp_rust::features::{
    GroupCreateOptions, GroupDescription, GroupMetadata, GroupParticipantOptions, GroupSubject,
    NewsletterMetadata, NewsletterRole, NewsletterState, NewsletterVerification,
    ParticipantChangeResponse, PreviousDescription, ProfilePictureLookup, ProfilePictureRequest,
    ProfilePictureTarget, ProfilePictureType,
};
use whatsapp_rust::pair_code::PairCodeOptions;
use whatsapp_rust::privacy_settings::{PrivacyCategory, PrivacyValue};
use whatsapp_rust::send::{EditOptions, PinDuration, RevokeType, SendOptions, SendRequest};
use whatsapp_rust::upload::UploadOptions;
use whatsapp_rust::wacore::proto_helpers::{MessageBuilderExt, MessageExt};
use whatsapp_rust::wacore::stanza::groups::GroupNotificationAction;
use whatsapp_rust::wacore::types::call::CallAction;
use whatsapp_rust::wacore::types::events::Event;
use whatsapp_rust::wacore::types::message::EditAttribute;
use whatsapp_rust::wacore::types::presence::{ChatActivity, PresenceStatus};
use whatsapp_rust::wacore_binary::JidExt;
use whatsapp_rust::waproto::protobuf::MessageField;
use whatsapp_rust::waproto::whatsapp as wa;
use whatsapp_rust::{
    Client, ErrorChainExt, Jid, MessageId, MessageRef, Reachability, StoreRelease,
};
use whatsapp_rust_sqlite_storage::SqliteStore;
use whatsapp_rust_tokio_transport::TokioWebSocketTransportFactory;
use whatsapp_rust_ureq_http_client::UreqHttpClient;

use crate::jid::{
    extract_group_invite_code, extract_newsletter_invite_code, strip_wa_ad, to_wa_jid,
};
use crate::qr::build_qr_login_response;

struct ActiveRuntime {
    bot: Option<Bot>,
    handle: Option<BotHandle>,
    client: Arc<Client>,
    store_release: StoreRelease,
}

#[derive(Clone)]
struct CachedQr {
    qr_code: String,
    duration_secs: u64,
    captured_at: Instant,
}

pub struct WhatsAppRustDeviceClient {
    device_id: String,
    session_db_path: PathBuf,
    event_tx: broadcast::Sender<BackendEvent>,
    pool: Option<SqlitePool>,
    max_file_size: usize,
    allow_private_urls: bool,
    runtime: Mutex<Option<ActiveRuntime>>,
    latest_qr: Arc<RwLock<Option<CachedQr>>>,
    contacts: Arc<RwLock<HashMap<String, ContactEntry>>>,
}

impl WhatsAppRustDeviceClient {
    async fn new(
        device_id: String,
        session_db_path: PathBuf,
        event_tx: broadcast::Sender<BackendEvent>,
        pool: Option<SqlitePool>,
        max_file_size: usize,
        allow_private_urls: bool,
    ) -> Result<Self, AppError> {
        let latest_qr = Arc::new(RwLock::new(None));
        let mut initial_contacts = HashMap::new();
        if let Some(ref p) = pool {
            for entry in ContactRepo::list_for_device(p, &device_id).await? {
                initial_contacts.insert(entry.jid.clone(), entry);
            }
        }
        let contacts = Arc::new(RwLock::new(initial_contacts));
        let active = Self::build_runtime(
            &device_id,
            &session_db_path,
            event_tx.clone(),
            Arc::clone(&latest_qr),
            Arc::clone(&contacts),
            pool.clone(),
        )
        .await?;

        Ok(Self {
            device_id,
            session_db_path,
            event_tx,
            pool,
            max_file_size: max_file_size.max(1),
            allow_private_urls,
            runtime: Mutex::new(Some(active)),
            latest_qr,
            contacts,
        })
    }

    async fn build_runtime(
        device_id: &str,
        session_db_path: &Path,
        event_tx: broadcast::Sender<BackendEvent>,
        latest_qr: Arc<RwLock<Option<CachedQr>>>,
        contacts: Arc<RwLock<HashMap<String, ContactEntry>>>,
        pool: Option<SqlitePool>,
    ) -> Result<ActiveRuntime, AppError> {
        if let Some(parent) = session_db_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let db_str = session_db_path.to_str().ok_or_else(|| {
            AppError::InvalidRequest("session_db_path contains invalid UTF-8".to_string())
        })?;

        let store = SqliteStore::open(db_str)
            .await
            .map_err(|e| AppError::Internal(format!("failed to open whatsapp-rust store: {e}")))?;

        let dev_id = device_id.to_string();
        let tx = event_tx.clone();
        let qr_cache = Arc::clone(&latest_qr);
        let contact_cache = Arc::clone(&contacts);

        let bot = Bot::builder()
            .with_backend(store)
            .with_transport_factory(TokioWebSocketTransportFactory::new())
            .with_http_client(UreqHttpClient::new())
            .on_event(move |event, client| {
                let dev_id = dev_id.clone();
                let tx = tx.clone();
                let qr_cache = Arc::clone(&qr_cache);
                let contact_cache = Arc::clone(&contact_cache);
                let pool = pool.clone();
                async move {
                    bridge_event(
                        &dev_id,
                        &client,
                        &event,
                        &tx,
                        &qr_cache,
                        &contact_cache,
                        pool.as_ref(),
                    )
                    .await;
                }
            })
            .build()
            .await
            .map_err(|e| AppError::Internal(format!("failed to build whatsapp-rust bot: {e}")))?;

        let client = bot.client();
        let store_release = client.store_release();

        Ok(ActiveRuntime {
            bot: Some(bot),
            handle: None,
            client,
            store_release,
        })
    }

    /// Ensure the background `Bot` driver is spawned and return its `Arc<Client>`.
    async fn ensure_running(&self) -> Result<Arc<Client>, AppError> {
        let (client, _) = self.ensure_running_with_state().await?;
        Ok(client)
    }

    /// Ensure the background `Bot` driver is spawned and return `(client, already_running)`.
    /// `already_running` is `false` when the `Bot` was newly spawned during this call.
    async fn ensure_running_with_state(&self) -> Result<(Arc<Client>, bool), AppError> {
        let mut guard = self.runtime.lock().await;
        if let Some(slot) = guard.as_mut() {
            if slot.client.reachability() != Reachability::Finished {
                let already_running = if let Some(bot) = slot.bot.take() {
                    slot.handle = Some(bot.spawn());
                    false
                } else {
                    true
                };
                return Ok((Arc::clone(&slot.client), already_running));
            }
            // Previous bot terminated; shut down and rebuild.
            let old = guard.take();
            if let Some(old_slot) = old {
                let release = old_slot.store_release.clone();
                drop(old_slot.bot);
                if let Some(handle) = old_slot.handle {
                    let _ = handle.shutdown().await;
                } else {
                    let _ = old_slot.client.shutdown().await;
                }
                drop(old_slot.client);
                let _ = tokio::time::timeout(Duration::from_secs(5), release.wait()).await;
            }
        }

        let mut fresh = Self::build_runtime(
            &self.device_id,
            &self.session_db_path,
            self.event_tx.clone(),
            Arc::clone(&self.latest_qr),
            Arc::clone(&self.contacts),
            self.pool.clone(),
        )
        .await?;
        if let Some(bot) = fresh.bot.take() {
            fresh.handle = Some(bot.spawn());
        }
        let client = Arc::clone(&fresh.client);
        *guard = Some(fresh);
        Ok((client, false))
    }

    async fn require_logged_in_client(&self) -> Result<Arc<Client>, AppError> {
        let guard = self.runtime.lock().await;
        let Some(slot) = guard.as_ref() else {
            return Err(AppError::DeviceNotLoggedIn(self.device_id.clone()));
        };
        if slot.client.reachability() == Reachability::Finished || !slot.client.is_logged_in() {
            return Err(AppError::DeviceNotLoggedIn(self.device_id.clone()));
        }
        Ok(Arc::clone(&slot.client))
    }

    async fn current_client(&self) -> Option<Arc<Client>> {
        self.runtime
            .lock()
            .await
            .as_ref()
            .map(|s| Arc::clone(&s.client))
    }
}

#[async_trait]
impl DeviceClient for WhatsAppRustDeviceClient {
    fn device_id(&self) -> &str {
        &self.device_id
    }

    async fn status(&self) -> DeviceStatusSnapshot {
        let Some(client) = self.current_client().await else {
            return DeviceStatusSnapshot {
                device_id: self.device_id.clone(),
                ..Default::default()
            };
        };
        let pn = client.pn();
        let jid = pn
            .as_ref()
            .map(|j| j.to_non_ad_string())
            .unwrap_or_default();
        let ad_jid = pn.as_ref().map(ToString::to_string).unwrap_or_default();
        DeviceStatusSnapshot {
            device_id: self.device_id.clone(),
            is_connected: client.is_socket_connected(),
            is_logged_in: client.is_logged_in(),
            jid,
            ad_jid,
            push_name: client.push_name(),
        }
    }

    async fn login_qr(&self) -> Result<QrLoginResponse, AppError> {
        if let Some(client) = self.current_client().await
            && client.is_logged_in()
        {
            return Err(AppError::InvalidRequest(format!(
                "device '{}' is already logged in",
                self.device_id
            )));
        }

        if let Some(cached) = self.latest_qr.read().await.clone()
            && cached_qr_is_valid(&cached)
        {
            return build_qr_login_response(
                &self.device_id,
                cached.qr_code,
                cached.duration_secs,
            );
        }

        let mut rx = self.event_tx.subscribe();
        let client = self.ensure_running().await?;

        if client.is_logged_in() {
            return Err(AppError::InvalidRequest(format!(
                "device '{}' is already logged in",
                self.device_id
            )));
        }

        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        loop {
            if let Some(cached) = self.latest_qr.read().await.clone()
                && cached_qr_is_valid(&cached)
            {
                return build_qr_login_response(
                    &self.device_id,
                    cached.qr_code,
                    cached.duration_secs,
                );
            }

            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(AppError::Internal(
                    "timed out waiting for WhatsApp QR code".to_string(),
                ));
            }

            match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(BackendEvent::DeviceQr {
                    qr_code,
                    expires_in_secs,
                    ..
                })) => {
                    return build_qr_login_response(&self.device_id, qr_code, expires_in_secs);
                }
                Ok(Ok(BackendEvent::DevicePaired { .. })) => {
                    return Err(AppError::InvalidRequest(format!(
                        "device '{}' completed pairing",
                        self.device_id
                    )));
                }
                Ok(Ok(_)) | Ok(Err(broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(broadcast::error::RecvError::Closed)) => {
                    return Err(AppError::Internal("event channel closed".to_string()));
                }
                Err(_) => {
                    return Err(AppError::Internal(
                        "timed out waiting for WhatsApp QR code".to_string(),
                    ));
                }
            }
        }
    }

    async fn login_with_code(&self, phone: &str) -> Result<String, AppError> {
        let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() < 7 {
            return Err(AppError::InvalidRequest(
                "phone number must contain at least 7 digits".to_string(),
            ));
        }

        let client = self.ensure_running().await?;
        if client.is_logged_in() {
            return Err(AppError::InvalidRequest(format!(
                "device '{}' is already logged in",
                self.device_id
            )));
        }

        client
            .wait_for_socket_ready(Duration::from_secs(30))
            .await
            .map_err(|e| AppError::Internal(format!("socket not ready for pairing: {e}")))?;

        let code = client
            .pair_with_code(PairCodeOptions {
                phone_number: digits,
                show_push_notification: true,
                ..Default::default()
            })
            .await
            .map_err(|e| AppError::Internal(format!("pair_with_code failed: {e}")))?;

        Ok(code)
    }

    async fn logout(&self) -> Result<(), AppError> {
        if let Some(client) = self.current_client().await
            && client.is_logged_in()
        {
            let _report = client.logout().await;
        }
        self.shutdown().await
    }

    async fn reconnect(&self) -> Result<(), AppError> {
        let is_paired = self
            .current_client()
            .await
            .is_some_and(|c| c.is_logged_in() || c.pn().is_some());
        if !is_paired {
            return Err(AppError::DeviceNotLoggedIn(self.device_id.clone()));
        }
        let (client, already_running) = self.ensure_running_with_state().await?;
        if already_running {
            client.reconnect_immediately().await;
        }
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        let old = self.runtime.lock().await.take();
        if let Some(slot) = old {
            let release = slot.store_release.clone();
            drop(slot.bot);
            if let Some(handle) = slot.handle {
                let _ = handle.shutdown().await;
            } else {
                let _ = slot.client.shutdown().await;
            }
            drop(slot.client);
            let _ = tokio::time::timeout(Duration::from_secs(5), release.wait()).await;
        }
        Ok(())
    }

    async fn send_text(&self, req: SendTextCmd) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;

        let has_context = req.reply_message_id.is_some()
            || !req.mentions.is_empty()
            || req.is_forwarded
            || req.duration_secs.is_some();

        let msg = if has_context {
            let mut ctx = wa::ContextInfo::default();
            if let Some(reply_id) = req.reply_message_id {
                ctx.stanza_id = Some(reply_id);
            }
            if !req.mentions.is_empty() {
                let mut mentioned = Vec::with_capacity(req.mentions.len());
                for m in &req.mentions {
                    mentioned.push(normalize_jid(m)?);
                }
                ctx.mentioned_jid = mentioned;
            }
            if req.is_forwarded {
                ctx.is_forwarded = Some(true);
                ctx.forwarding_score = Some(1);
            }
            if let Some(dur) = req.duration_secs {
                ctx.expiration = Some(dur);
            }
            wa::Message::text_with_context(req.message, ctx)
        } else {
            wa::Message::text(req.message)
        };

        let mut opts = SendOptions::default();
        if let Some(dur) = req.duration_secs {
            opts = opts.with_ephemeral_expiration(dur);
        }
        if let Some(ref id) = req.message_id {
            opts = opts.with_message_id(parse_message_id(id)?);
        }

        let res = client
            .send(SendRequest::new(&to, msg).with_options(opts))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "send_text failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn send_media(&self, req: SendMediaCmd) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;

        let media_type = match req.kind {
            MediaKind::Image => MediaType::Image,
            MediaKind::Video => MediaType::Video,
            MediaKind::Audio => {
                if req.ptt {
                    MediaType::Ptt
                } else {
                    MediaType::Audio
                }
            }
            MediaKind::File => MediaType::Document,
            MediaKind::Sticker => MediaType::Sticker,
        };

        let mut upload_mime = req.mime_type.clone();
        let mut img_dims: Option<(u32, u32)> = None;
        let mut img_thumbnail: Option<Vec<u8>> = None;

        let (
            meta_url,
            meta_direct_path,
            meta_media_key,
            meta_file_sha256,
            meta_file_enc_sha256,
            meta_file_length,
            media_key_timestamp,
            streaming_sidecar,
        ) = if let Some(reused) = req.reused_upload {
            (
                reused.url,
                reused.direct_path,
                reused.media_key,
                reused.file_sha256,
                reused.file_enc_sha256,
                reused.file_length.max(0) as u64,
                None,
                None,
            )
        } else {
            let upload_bytes = if req.kind == MediaKind::Image && req.compress {
                let prepared = compress_image_if_applicable(&req.data, &req.mime_type);
                upload_mime = prepared.mime_type;
                img_dims = prepared.width.zip(prepared.height);
                img_thumbnail = prepared.jpeg_thumbnail;
                prepared.bytes
            } else {
                req.data.to_vec()
            };

            let upload = client
                .upload(upload_bytes, media_type, UploadOptions::default())
                .await
                .map_err(|e| map_wa_error(&self.device_id, "media upload failed", e))?;

            (
                upload.url,
                upload.direct_path,
                upload.media_key.to_vec(),
                upload.file_sha256.to_vec(),
                upload.file_enc_sha256.to_vec(),
                upload.file_length,
                Some(upload.media_key_timestamp),
                upload.streaming_sidecar,
            )
        };

        let uploaded_meta = UploadedMediaMetadata {
            url: meta_url.clone(),
            direct_path: meta_direct_path.clone(),
            media_key: meta_media_key.clone(),
            file_sha256: meta_file_sha256.clone(),
            file_enc_sha256: meta_file_enc_sha256.clone(),
            file_length: meta_file_length as i64,
        };

        let ctx = build_send_context(
            req.reply_message_id.as_deref(),
            req.is_forwarded,
            req.duration_secs,
        );

        let mut msg = wa::Message::default();
        match req.kind {
            MediaKind::Image => {
                let mut img = wa::message::ImageMessage::default();
                img.url = (!meta_url.is_empty()).then_some(meta_url);
                img.direct_path = (!meta_direct_path.is_empty()).then_some(meta_direct_path);
                img.media_key = (!meta_media_key.is_empty()).then_some(meta_media_key);
                img.file_sha256 = (!meta_file_sha256.is_empty()).then_some(meta_file_sha256);
                img.file_enc_sha256 =
                    (!meta_file_enc_sha256.is_empty()).then_some(meta_file_enc_sha256);
                img.file_length = (meta_file_length > 0).then_some(meta_file_length);
                img.media_key_timestamp = media_key_timestamp;
                img.mimetype = Some(upload_mime);
                img.caption = req.caption;
                if let Some((w, h)) = img_dims {
                    img.width = Some(w);
                    img.height = Some(h);
                }
                if let Some(thumb) = img_thumbnail {
                    img.jpeg_thumbnail = Some(thumb);
                }
                if req.view_once {
                    img.view_once = Some(true);
                }
                if let Some(c) = ctx {
                    img.context_info = MessageField::some(c);
                }
                msg.image_message = MessageField::some(img);
            }
            MediaKind::Video => {
                let mut vid = wa::message::VideoMessage::default();
                vid.url = (!meta_url.is_empty()).then_some(meta_url);
                vid.direct_path = (!meta_direct_path.is_empty()).then_some(meta_direct_path);
                vid.media_key = (!meta_media_key.is_empty()).then_some(meta_media_key);
                vid.file_sha256 = (!meta_file_sha256.is_empty()).then_some(meta_file_sha256);
                vid.file_enc_sha256 =
                    (!meta_file_enc_sha256.is_empty()).then_some(meta_file_enc_sha256);
                vid.file_length = (meta_file_length > 0).then_some(meta_file_length);
                vid.media_key_timestamp = media_key_timestamp;
                vid.streaming_sidecar = streaming_sidecar;
                vid.mimetype = Some(upload_mime);
                vid.caption = req.caption;
                vid.seconds = req.media_duration_secs;
                if req.view_once {
                    vid.view_once = Some(true);
                }
                if let Some(c) = ctx {
                    vid.context_info = MessageField::some(c);
                }
                msg.video_message = MessageField::some(vid);
            }
            MediaKind::Audio => {
                let mut aud = wa::message::AudioMessage::default();
                aud.url = (!meta_url.is_empty()).then_some(meta_url);
                aud.direct_path = (!meta_direct_path.is_empty()).then_some(meta_direct_path);
                aud.media_key = (!meta_media_key.is_empty()).then_some(meta_media_key);
                aud.file_sha256 = (!meta_file_sha256.is_empty()).then_some(meta_file_sha256);
                aud.file_enc_sha256 =
                    (!meta_file_enc_sha256.is_empty()).then_some(meta_file_enc_sha256);
                aud.file_length = (meta_file_length > 0).then_some(meta_file_length);
                aud.media_key_timestamp = media_key_timestamp;
                aud.streaming_sidecar = streaming_sidecar;
                aud.mimetype = Some(upload_mime);
                aud.ptt = Some(req.ptt);
                aud.seconds = req.media_duration_secs;
                if req.view_once {
                    aud.view_once = Some(true);
                }
                if let Some(c) = ctx {
                    aud.context_info = MessageField::some(c);
                }
                msg.audio_message = MessageField::some(aud);
            }
            MediaKind::File => {
                let mut doc = wa::message::DocumentMessage::default();
                doc.url = (!meta_url.is_empty()).then_some(meta_url);
                doc.direct_path = (!meta_direct_path.is_empty()).then_some(meta_direct_path);
                doc.media_key = (!meta_media_key.is_empty()).then_some(meta_media_key);
                doc.file_sha256 = (!meta_file_sha256.is_empty()).then_some(meta_file_sha256);
                doc.file_enc_sha256 =
                    (!meta_file_enc_sha256.is_empty()).then_some(meta_file_enc_sha256);
                doc.file_length = (meta_file_length > 0).then_some(meta_file_length);
                doc.media_key_timestamp = media_key_timestamp;
                doc.mimetype = Some(upload_mime);
                doc.file_name = req.filename.clone();
                doc.title = req.filename;
                doc.caption = req.caption;
                if let Some(c) = ctx {
                    doc.context_info = MessageField::some(c);
                }
                msg.document_message = MessageField::some(doc);
            }
            MediaKind::Sticker => {
                let mut stk = wa::message::StickerMessage::default();
                stk.url = (!meta_url.is_empty()).then_some(meta_url);
                stk.direct_path = (!meta_direct_path.is_empty()).then_some(meta_direct_path);
                stk.media_key = (!meta_media_key.is_empty()).then_some(meta_media_key);
                stk.file_sha256 = (!meta_file_sha256.is_empty()).then_some(meta_file_sha256);
                stk.file_enc_sha256 =
                    (!meta_file_enc_sha256.is_empty()).then_some(meta_file_enc_sha256);
                stk.file_length = (meta_file_length > 0).then_some(meta_file_length);
                stk.media_key_timestamp = media_key_timestamp;
                stk.mimetype = Some(upload_mime);
                if let Some(c) = ctx {
                    stk.context_info = MessageField::some(c);
                }
                msg.sticker_message = MessageField::some(stk);
            }
        }

        let mut opts = SendOptions::default();
        if let Some(dur) = req.duration_secs {
            opts = opts.with_ephemeral_expiration(dur);
        }
        if let Some(ref id) = req.message_id {
            opts = opts.with_message_id(parse_message_id(id)?);
        }

        let res = client
            .send(SendRequest::new(&to, msg).with_options(opts))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "send_media failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: Some(uploaded_meta),
        })
    }

    async fn send_contact(&self, req: SendContactCmd) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;

        let digits: String = req
            .contact_phone
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let vcard = format!(
            "BEGIN:VCARD\nVERSION:3.0\nFN:{}\nTEL;type=CELL;type=VOICE;waid={}:{}\nEND:VCARD",
            req.contact_name, digits, req.contact_phone
        );

        let mut msg = wa::Message::default();
        let mut contact = wa::message::ContactMessage::default();
        contact.display_name = Some(req.contact_name);
        contact.vcard = Some(vcard);
        msg.contact_message = MessageField::some(contact);

        let mut opts = SendOptions::default();
        if let Some(ref id) = req.message_id {
            opts = opts.with_message_id(parse_message_id(id)?);
        }

        let res = client
            .send(SendRequest::new(&to, msg).with_options(opts))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "send_contact failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn send_link(&self, req: SendLinkCmd) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;

        let text = match req.caption {
            Some(c) if !c.trim().is_empty() => format!("{c}\n{}", req.link),
            _ => req.link.clone(),
        };

        let preview = fetch_link_preview(&req.link, self.allow_private_urls).await;

        let mut msg = wa::Message::default();
        let mut ext = wa::message::ExtendedTextMessage::default();
        ext.text = Some(text);
        ext.matched_text = Some(req.link);
        if let Some(p) = preview {
            ext.title = p.title;
            ext.description = p.description;
            ext.jpeg_thumbnail = p.jpeg_thumbnail;
        }
        msg.extended_text_message = MessageField::some(ext);

        let mut opts = SendOptions::default();
        if let Some(ref id) = req.message_id {
            opts = opts.with_message_id(parse_message_id(id)?);
        }

        let res = client
            .send(SendRequest::new(&to, msg).with_options(opts))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "send_link failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn send_location(&self, req: SendLocationCmd) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;

        let mut msg = wa::Message::default();
        let mut loc = wa::message::LocationMessage::default();
        loc.degrees_latitude = Some(req.latitude);
        loc.degrees_longitude = Some(req.longitude);
        loc.name = req.name;
        loc.address = req.address;
        msg.location_message = MessageField::some(loc);

        let mut opts = SendOptions::default();
        if let Some(ref id) = req.message_id {
            opts = opts.with_message_id(parse_message_id(id)?);
        }

        let res = client
            .send(SendRequest::new(&to, msg).with_options(opts))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "send_location failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn send_poll(&self, req: SendPollCmd) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;
        let selectable_count = req.max_answer.unwrap_or(1);
        let validated_options = validate_poll_options(&req.options, selectable_count)?;

        let res = if let Some(ref id) = req.message_id {
            let msg_id = parse_message_id(id)?;
            let msg = build_custom_poll_message(&req.question, &validated_options, selectable_count);
            client
                .send(
                    SendRequest::new(&to, msg)
                        .with_options(SendOptions::default().with_message_id(msg_id)),
                )
                .await
                .map_err(|e| map_wa_error(&self.device_id, "send_poll failed", e))?
        } else {
            let created = client
                .polls()
                .create(to, &req.question, &validated_options, selectable_count)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "send_poll failed", e))?;
            created.send_result().clone()
        };

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn send_interactive(
        &self,
        req: SendInteractiveCmd,
    ) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let to = to_wa_jid(&req.phone)?;

        let mut msg = wa::Message::default();
        let mut interactive = wa::message::InteractiveMessage::default();
        interactive.body = MessageField::some({
            let mut b = wa::message::interactive_message::Body::default();
            b.text = Some(req.body);
            b
        });
        if let Some(footer) = req.footer {
            interactive.footer = MessageField::some({
                let mut f = wa::message::interactive_message::Footer::default();
                f.text = Some(footer);
                f
            });
        }

        if !req.cards.is_empty() {
            let mut cards = Vec::with_capacity(req.cards.len());
            for c in req.cards {
                let mut card_msg = wa::message::InteractiveMessage::default();
                let mut header = wa::message::interactive_message::Header::default();
                header.title = Some(c.title);

                if let Some(image_url) = c
                    .image_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let (bytes, content_type) = fetch_bounded_url(
                        image_url,
                        self.max_file_size,
                        Duration::from_secs(15),
                        self.allow_private_urls,
                    )
                    .await?;
                    if bytes.is_empty() {
                        return Err(AppError::InvalidRequest(
                            "card image_url returned empty body".to_string(),
                        ));
                    }
                    let upload = client
                        .upload(bytes, MediaType::Image, UploadOptions::default())
                        .await
                        .map_err(|e| {
                            map_wa_error(&self.device_id, "card image upload failed", e)
                        })?;
                    let mut img = wa::message::ImageMessage::default();
                    img.url = Some(upload.url);
                    img.direct_path = Some(upload.direct_path);
                    img.media_key = Some(upload.media_key.to_vec());
                    img.file_sha256 = Some(upload.file_sha256.to_vec());
                    img.file_enc_sha256 = Some(upload.file_enc_sha256.to_vec());
                    img.file_length = Some(upload.file_length);
                    img.media_key_timestamp = Some(upload.media_key_timestamp);
                    img.mimetype = Some(content_type.unwrap_or_else(|| "image/jpeg".to_string()));
                    header.has_media_attachment = Some(true);
                    header.media = Some(
                        wa::message::interactive_message::header::Media::ImageMessage(Box::new(
                            img,
                        )),
                    );
                }

                card_msg.header = MessageField::some(header);
                if let Some(b_text) = c.body {
                    card_msg.body = MessageField::some({
                        let mut b = wa::message::interactive_message::Body::default();
                        b.text = Some(b_text);
                        b
                    });
                }
                if let Some(f_text) = c.footer {
                    card_msg.footer = MessageField::some({
                        let mut f = wa::message::interactive_message::Footer::default();
                        f.text = Some(f_text);
                        f
                    });
                }
                let nf_buttons = c
                    .buttons
                    .into_iter()
                    .map(|btn| {
                        let mut nb =
                            wa::message::interactive_message::native_flow_message::NativeFlowButton::default();
                        nb.name = Some("quick_reply".to_string());
                        nb.button_params_json = Some(
                            serde_json::json!({
                                "display_text": btn.title,
                                "id": btn.id,
                            })
                            .to_string(),
                        );
                        nb
                    })
                    .collect();
                let mut nf = wa::message::interactive_message::NativeFlowMessage::default();
                nf.buttons = nf_buttons;
                card_msg.interactive_message = Some(
                    wa::message::interactive_message::InteractiveMessage::NativeFlowMessage(
                        Box::new(nf),
                    ),
                );
                cards.push(card_msg);
            }

            let mut carousel = wa::message::interactive_message::CarouselMessage::default();
            carousel.cards = cards;
            interactive.interactive_message = Some(
                wa::message::interactive_message::InteractiveMessage::CarouselMessage(Box::new(
                    carousel,
                )),
            );
        } else {
            let nf_buttons = req
                .buttons
                .into_iter()
                .map(|btn| {
                    let mut nb =
                        wa::message::interactive_message::native_flow_message::NativeFlowButton::default();
                    nb.name = Some("quick_reply".to_string());
                    nb.button_params_json = Some(
                        serde_json::json!({
                            "display_text": btn.title,
                            "id": btn.id,
                        })
                        .to_string(),
                    );
                    nb
                })
                .collect();
            let mut nf = wa::message::interactive_message::NativeFlowMessage::default();
            nf.buttons = nf_buttons;
            interactive.interactive_message = Some(
                wa::message::interactive_message::InteractiveMessage::NativeFlowMessage(Box::new(
                    nf,
                )),
            );
        }

        msg.interactive_message = MessageField::some(interactive);

        let mut opts = SendOptions::default();
        if let Some(ref id) = req.message_id {
            opts = opts.with_message_id(parse_message_id(id)?);
        }

        let res = client
            .send(SendRequest::new(&to, msg).with_options(opts))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "send_interactive failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "sent".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn send_presence(&self, available: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let res = if available {
            client.presence().set_available().await
        } else {
            client.presence().set_unavailable().await
        };
        res.map_err(|e| map_wa_error(&self.device_id, "send_presence failed", e))
    }

    async fn send_chat_presence(
        &self,
        chat_jid: &str,
        action: ChatPresenceAction,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let res = match action {
            ChatPresenceAction::Start => client.chatstate().send_composing(&jid).await,
            ChatPresenceAction::Stop => client.chatstate().send_paused(&jid).await,
        };
        res.map_err(|e| map_wa_error(&self.device_id, "send_chat_presence failed", e))
    }

    async fn revoke_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        ctx: MessageTargetContext,
    ) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let revoke_type = if ctx.from_me {
            RevokeType::Sender
        } else {
            if !jid.is_group() {
                return Err(AppError::InvalidRequest(
                    "admin revoke is only valid for group chats".to_string(),
                ));
            }
            let p = ctx
                .participant
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AppError::InvalidRequest(
                        "participant is required to revoke another user's group message"
                            .to_string(),
                    )
                })?;
            RevokeType::Admin {
                original_sender: to_wa_jid(p)?,
            }
        };
        let res = client
            .revoke_message_raw(jid, message_id, revoke_type)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "revoke_message failed", e))?;
        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "revoked".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn delete_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let msg_id = MessageId::try_from(message_id.to_string())
            .map_err(|e| AppError::InvalidRequest(format!("invalid message_id: {e}")))?;
        let participant_jid = parse_optional_participant(ctx.participant.as_deref())?;
        let target = MessageRef::new(&jid, msg_id, participant_jid.as_ref(), ctx.from_me)
            .map_err(|e| AppError::InvalidRequest(format!("invalid message ref: {e}")))?;
        client
            .chat_actions()
            .delete_message_for_me(&target, false, None)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "delete_message failed", e))
    }

    async fn react_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        emoji: &str,
        ctx: MessageTargetContext,
    ) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let participant_jid = parse_optional_participant(ctx.participant.as_deref())?;
        let mut key = wa::MessageKey::default();
        key.remote_jid = Some(jid.to_string());
        key.from_me = Some(ctx.from_me);
        key.participant = participant_jid.map(|p| p.to_string());
        key.id = Some(message_id.to_string());

        let res = client
            .send_reaction_raw(jid, key, emoji)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "react_message failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "reacted".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn update_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        new_text: &str,
    ) -> Result<SendMessageOutcome, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let res = client
            .edit_message_raw(
                jid,
                message_id,
                wa::Message::text(new_text),
                EditOptions::default(),
            )
            .await
            .map_err(|e| map_wa_error(&self.device_id, "update_message failed", e))?;

        Ok(SendMessageOutcome {
            message_id: res.message_id.to_string(),
            status: "edited".to_string(),
            chat_jid: res.to.to_string(),
            timestamp: now_rfc3339(),
            media: None,
        })
    }

    async fn mark_read(
        &self,
        chat_jid: &str,
        message_ids: Vec<String>,
        participant: Option<&str>,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let participant_jid = parse_optional_participant(participant)?;
        let refs: Vec<&str> = message_ids.iter().map(String::as_str).collect();
        client
            .mark_as_read(&jid, participant_jid.as_ref(), &refs)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "mark_read failed", e))
    }

    async fn mark_played(
        &self,
        chat_jid: &str,
        message_id: &str,
        participant: Option<&str>,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let participant_jid = parse_optional_participant(participant)?;
        client
            .mark_as_played(&jid, participant_jid.as_ref(), &[message_id])
            .await
            .map_err(|e| map_wa_error(&self.device_id, "mark_played failed", e))
    }

    async fn star_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        starred: bool,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let msg_id = MessageId::try_from(message_id.to_string())
            .map_err(|e| AppError::InvalidRequest(format!("invalid message_id: {e}")))?;
        let participant_jid = parse_optional_participant(ctx.participant.as_deref())?;
        let target = MessageRef::new(&jid, msg_id, participant_jid.as_ref(), ctx.from_me)
            .map_err(|e| AppError::InvalidRequest(format!("invalid message ref: {e}")))?;
        let res = if starred {
            client.chat_actions().star_message(&target).await
        } else {
            client.chat_actions().unstar_message(&target).await
        };
        res.map_err(|e| map_wa_error(&self.device_id, "star_message failed", e))
    }

    async fn pin_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        pinned: bool,
        duration_secs: Option<u32>,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let participant_jid = parse_optional_participant(ctx.participant.as_deref())?;
        let mut key = wa::MessageKey::default();
        key.remote_jid = Some(jid.to_string());
        key.from_me = Some(ctx.from_me);
        key.participant = participant_jid.map(|p| p.to_string());
        key.id = Some(message_id.to_string());

        let res = if pinned {
            let duration = match duration_secs {
                Some(s) if s <= 86_400 => PinDuration::Hours24,
                Some(s) if s >= 2_592_000 => PinDuration::Days30,
                _ => PinDuration::Days7,
            };
            client.pin_message_raw(jid, key, duration).await
        } else {
            client.unpin_message_raw(jid, key).await
        };
        res.map(|_| ())
            .map_err(|e| map_wa_error(&self.device_id, "pin_message failed", e))
    }

    async fn download_media(
        &self,
        media_ref: MediaDownloadRef,
    ) -> Result<DownloadedMedia, AppError> {
        let client = self.require_logged_in_client().await?;
        let media_type = match media_ref.media_type.as_str() {
            "image" => MediaType::Image,
            "video" => MediaType::Video,
            "audio" => MediaType::Audio,
            "ptt" => MediaType::Ptt,
            "sticker" => MediaType::Sticker,
            _ => MediaType::Document,
        };

        let limits = DownloadLimits::new(
            self.max_file_size as u64 + 1024,
            self.max_file_size as u64,
        );

        let bytes = if media_ref.direct_path.trim().is_empty() && !media_ref.url.trim().is_empty() {
            let stored = StoredMediaDownloadable {
                direct_path: None,
                static_url: Some(media_ref.url.clone()),
                media_key: media_ref.media_key.clone(),
                file_sha256: media_ref.file_sha256.clone(),
                file_enc_sha256: media_ref.file_enc_sha256.clone(),
                file_length: (media_ref.file_length > 0).then_some(media_ref.file_length),
                media_type,
            };
            client
                .download(&stored, limits)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "media download failed", e))?
        } else {
            let file_sha256 = media_ref.file_sha256.as_deref().ok_or_else(|| {
                AppError::InvalidRequest("media_ref is missing file_sha256".to_string())
            })?;

            let params = if let Some(media_key) = media_ref.media_key.as_deref() {
                if let Some(file_enc_sha256) = media_ref.file_enc_sha256.as_deref() {
                    DownloadParams::encrypted(
                        &media_ref.direct_path,
                        media_key,
                        file_sha256,
                        file_enc_sha256,
                        media_ref.file_length,
                        media_type,
                    )
                } else {
                    DownloadParams::reupload(
                        &media_ref.direct_path,
                        media_key,
                        file_sha256,
                        media_ref.file_length,
                        media_type,
                    )
                }
            } else {
                DownloadParams::plaintext(
                    &media_ref.direct_path,
                    file_sha256,
                    media_ref.file_length,
                    media_type,
                )
            }
            .map_err(|e| AppError::InvalidRequest(format!("invalid media download params: {e}")))?;

            client
                .download(&params, limits)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "media download failed", e))?
        };

        Ok(DownloadedMedia {
            data: Bytes::from(bytes),
            mime_type: media_ref.mime_type,
            filename: media_ref.filename,
            media_type: media_ref.media_type,
        })
    }

    async fn user_info(&self, phone_or_jid: &str) -> Result<UserInfoResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(phone_or_jid)?;
        let map = client
            .contacts()
            .get_user_info(std::slice::from_ref(&jid))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "user_info failed", e))?;

        let entry = map
            .get(&jid)
            .or_else(|| map.values().next())
            .ok_or_else(|| AppError::NotFound(format!("user '{jid}' not found")))?;

        let devices = entry
            .devices
            .iter()
            .map(|d| format!("{}:{}@{}", entry.jid.user, d, entry.jid.server))
            .collect();

        Ok(UserInfoResult {
            jid: entry.jid.to_string(),
            verified_name: entry.verified_name.as_ref().and_then(|v| v.name.clone()),
            status: entry.status.clone(),
            picture_id: entry.picture_id.clone(),
            devices,
        })
    }

    async fn user_avatar(
        &self,
        phone_or_jid: &str,
        is_preview: bool,
        is_community: bool,
    ) -> Result<AvatarResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(phone_or_jid)?;
        let target = if is_community {
            ProfilePictureTarget::Community(&jid)
        } else if jid.is_group() {
            ProfilePictureTarget::Group(&jid)
        } else {
            ProfilePictureTarget::Contact(&jid)
        };
        let pic_type = if is_preview {
            ProfilePictureType::Preview
        } else {
            ProfilePictureType::Full
        };

        let lookup = client
            .pictures()
            .lookup(ProfilePictureRequest::new(target, pic_type))
            .await
            .map_err(|e| map_wa_error(&self.device_id, "user_avatar lookup failed", e))?;

        match lookup {
            ProfilePictureLookup::Found(pic) => Ok(AvatarResult {
                url: pic.url,
                id: pic.id,
                avatar_type: if is_preview { "preview" } else { "full" }.to_string(),
            }),
            ProfilePictureLookup::NotFound => Err(AppError::AvatarNotSet),
            ProfilePictureLookup::NotAuthorized => Err(AppError::AvatarHidden),
            ProfilePictureLookup::Unchanged | _ => Err(AppError::AvatarNotSet),
        }
    }

    async fn set_avatar(&self, image_bytes: Bytes) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        if image_bytes.is_empty() {
            client
                .profile()
                .remove_profile_picture()
                .await
                .map_err(|e| map_wa_error(&self.device_id, "remove_profile_picture failed", e))?;
        } else {
            client
                .profile()
                .set_profile_picture(image_bytes.to_vec())
                .await
                .map_err(|e| map_wa_error(&self.device_id, "set_profile_picture failed", e))?;
        }
        Ok(())
    }

    async fn set_push_name(&self, name: &str) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let outcome = client
            .profile()
            .set_push_name(name)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "set_push_name failed", e))?;
        if let whatsapp_rust::PushNameOutcome::SyncPending { source } = outcome {
            warn!(device_id = %self.device_id, error = %source, "push name updated locally; app-state sync pending");
        }
        Ok(())
    }

    async fn privacy_settings(&self) -> Result<PrivacySettingsResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let resp = client
            .fetch_privacy_settings()
            .await
            .map_err(|e| map_wa_error(&self.device_id, "fetch_privacy_settings failed", e))?;

        let read_val = |cat: PrivacyCategory| -> String {
            resp.get_value(&cat)
                .map(privacy_value_to_str)
                .unwrap_or_else(|| "unknown".to_string())
        };

        Ok(PrivacySettingsResult {
            group_add: read_val(PrivacyCategory::GroupAdd),
            last_seen: read_val(PrivacyCategory::Last),
            status: read_val(PrivacyCategory::Status),
            profile: read_val(PrivacyCategory::Profile),
            read_receipts: read_val(PrivacyCategory::ReadReceipts),
        })
    }

    async fn check_phones(&self, phones: Vec<String>) -> Result<Vec<PhoneCheckResult>, AppError> {
        let client = self.require_logged_in_client().await?;
        let mut parsed: Vec<(String, Jid)> = Vec::with_capacity(phones.len());
        for phone in phones {
            let jid = to_wa_jid(&phone)?;
            parsed.push((phone, jid));
        }
        let jids: Vec<Jid> = parsed.iter().map(|(_, j)| j.clone()).collect();
        let results = client
            .contacts()
            .is_on_whatsapp(&jids)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "is_on_whatsapp failed", e))?;

        Ok(parsed
            .into_iter()
            .map(|(query, q_jid)| {
                let matched = results
                    .iter()
                    .find(|r| r.jid.user == q_jid.user)
                    .or_else(|| results.iter().find(|r| phones_match(&r.jid.user, &q_jid.user)));
                PhoneCheckResult {
                    query,
                    is_on_whatsapp: matched.is_some_and(|r| r.is_registered),
                    jid: matched
                        .filter(|r| r.is_registered)
                        .map(|r| r.jid.to_string()),
                }
            })
            .collect())
    }

    async fn business_profile(
        &self,
        phone_or_jid: &str,
    ) -> Result<BusinessProfileResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(phone_or_jid)?;
        let profile = client
            .get_business_profile(&jid)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "get_business_profile failed", e))?;

        let Some(p) = profile else {
            return Err(AppError::NotFound(format!(
                "business profile for '{jid}' not found"
            )));
        };

        Ok(BusinessProfileResult {
            jid: p.wid.map(|j| j.to_string()).unwrap_or_else(|| jid.to_string()),
            address: p.address,
            description: (!p.description.is_empty()).then_some(p.description),
            email: p.email,
            website: p.website.into_iter().next(),
            category: p.categories.into_iter().next().map(|c| c.name),
        })
    }

    async fn list_contacts(&self) -> Result<Vec<ContactEntry>, AppError> {
        let _client = self.require_logged_in_client().await?;
        if let Some(ref pool) = self.pool {
            return ContactRepo::list_for_device(pool, &self.device_id).await;
        }
        let mut entries: Vec<ContactEntry> =
            self.contacts.read().await.values().cloned().collect();
        entries.sort_by(|a, b| a.jid.cmp(&b.jid));
        Ok(entries)
    }

    async fn list_blocklist(&self) -> Result<Vec<String>, AppError> {
        let client = self.require_logged_in_client().await?;
        let list = client
            .blocking()
            .get_blocklist()
            .await
            .map_err(|e| map_wa_error(&self.device_id, "get_blocklist failed", e))?;
        Ok(list.into_iter().map(|e| e.jid.to_string()).collect())
    }

    async fn set_block(&self, jid: &str, blocked: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let parsed = to_wa_jid(jid)?;
        let res = if blocked {
            client.blocking().block(&parsed).await
        } else {
            client.blocking().unblock(&parsed).await
        };
        res.map_err(|e| map_wa_error(&self.device_id, "set_block failed", e))
    }

    async fn subscribe_presence(&self, jid: &str) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let parsed = to_wa_jid(jid)?;
        client
            .presence()
            .subscribe(parsed)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "subscribe_presence failed", e))
    }

    async fn set_chat_read(&self, chat_jid: &str, read: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        client
            .chat_actions()
            .mark_chat_as_read(&jid, read, None)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "set_chat_read failed", e))
    }

    async fn set_chat_pin(&self, chat_jid: &str, pinned: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let res = if pinned {
            client.chat_actions().pin_chat(&jid).await
        } else {
            client.chat_actions().unpin_chat(&jid).await
        };
        res.map_err(|e| map_wa_error(&self.device_id, "set_chat_pin failed", e))
    }

    async fn set_chat_archive(&self, chat_jid: &str, archived: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let res = if archived {
            client.chat_actions().archive_chat(&jid, None).await
        } else {
            client.chat_actions().unarchive_chat(&jid, None).await
        };
        res.map_err(|e| map_wa_error(&self.device_id, "set_chat_archive failed", e))
    }

    async fn set_chat_disappearing(
        &self,
        chat_jid: &str,
        duration_secs: u32,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        if jid.is_group() {
            client
                .groups()
                .set_ephemeral(jid, duration_secs)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "set_ephemeral failed", e))
        } else {
            client
                .set_chat_disappearing_timer(jid, duration_secs)
                .await
                .map(|_| ())
                .map_err(|e| {
                    map_wa_error(&self.device_id, "set_chat_disappearing_timer failed", e)
                })
        }
    }

    async fn request_chat_history(
        &self,
        chat_jid: &str,
        oldest_msg_id: &str,
        oldest_from_me: bool,
        count: u32,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(chat_jid)?;
        let now_ms = Utc::now().timestamp_millis();
        client
            .fetch_message_history(&jid, oldest_msg_id, oldest_from_me, now_ms, count as i32)
            .await
            .map(|_| ())
            .map_err(|e| map_wa_error(&self.device_id, "fetch_message_history failed", e))
    }

    async fn list_joined_groups(
        &self,
        with_participants: bool,
    ) -> Result<Vec<GroupInfoResult>, AppError> {
        let client = self.require_logged_in_client().await?;
        let overviews = client
            .groups()
            .list_participating()
            .await
            .map_err(|e| map_wa_error(&self.device_id, "list_participating failed", e))?;

        if !with_participants {
            return Ok(overviews
                .into_iter()
                .map(|ov| GroupInfoResult {
                    jid: ov.id.to_string(),
                    name: ov.subject.unwrap_or_default(),
                    topic: None,
                    owner_jid: None,
                    is_locked: false,
                    is_announce: false,
                    is_ephemeral: false,
                    ephemeral_expiration: 0,
                    participant_count: ov.participant_count.unwrap_or(0) as usize,
                    participants: Vec::new(),
                })
                .collect());
        }

        let semaphore = Arc::new(Semaphore::new(8));
        let mut set = JoinSet::new();
        let count = overviews.len();
        for (idx, ov) in overviews.into_iter().enumerate() {
            let client = Arc::clone(&client);
            let sem = Arc::clone(&semaphore);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await;
                let info = match client.groups().fetch_metadata(&ov.id).await {
                    Ok(mut meta) => {
                        client.groups().resolve_participant_addresses(&mut meta).await;
                        map_group_metadata(meta)
                    }
                    Err(e) => {
                        warn!(group = %ov.id, error = %e, "failed to fetch group metadata");
                        GroupInfoResult {
                            jid: ov.id.to_string(),
                            name: ov.subject.unwrap_or_default(),
                            topic: None,
                            owner_jid: None,
                            is_locked: false,
                            is_announce: false,
                            is_ephemeral: false,
                            ephemeral_expiration: 0,
                            participant_count: ov.participant_count.unwrap_or(0) as usize,
                            participants: Vec::new(),
                        }
                    }
                };
                (idx, info)
            });
        }

        let mut ordered = Vec::with_capacity(count);
        while let Some(res) = set.join_next().await {
            if let Ok(item) = res {
                ordered.push(item);
            }
        }
        ordered.sort_by_key(|(idx, _)| *idx);
        Ok(ordered.into_iter().map(|(_, info)| info).collect())
    }

    async fn group_info(&self, group_jid: &str) -> Result<GroupInfoResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let jid = to_wa_jid(group_jid)?;
        let mut meta = client
            .groups()
            .fetch_metadata(&jid)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "fetch_metadata failed", e))?;
        client.groups().resolve_participant_addresses(&mut meta).await;
        Ok(map_group_metadata(meta))
    }

    async fn create_group(
        &self,
        title: &str,
        participants: Vec<String>,
    ) -> Result<GroupInfoResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let mut opts_participants = Vec::with_capacity(participants.len());
        for p in participants {
            let jid = to_wa_jid(&p)?;
            opts_participants.push(GroupParticipantOptions::new(jid));
        }
        let options = GroupCreateOptions::builder()
            .subject(title)
            .participants(opts_participants)
            .build();
        let created = client
            .groups()
            .create_group(options)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "create_group failed", e))?;
        Ok(map_group_metadata(created.metadata))
    }

    async fn update_group_participants(
        &self,
        group_jid: &str,
        participants: Vec<String>,
        action: ParticipantAction,
    ) -> Result<Vec<ParticipantActionOutcome>, AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        let mut p_jids = Vec::with_capacity(participants.len());
        for p in participants {
            p_jids.push(to_wa_jid(&p)?);
        }

        let resp = match action {
            ParticipantAction::Add => client.groups().add_participants(gjid, &p_jids).await,
            ParticipantAction::Remove => client.groups().remove_participants(gjid, &p_jids).await,
            ParticipantAction::Promote => client.groups().promote_participants(gjid, &p_jids).await,
            ParticipantAction::Demote => client.groups().demote_participants(gjid, &p_jids).await,
        }
        .map_err(|e| map_wa_error(&self.device_id, "update_group_participants failed", e))?;

        Ok(resp.into_iter().map(map_participant_change).collect())
    }

    async fn join_group_with_link(&self, link_or_code: &str) -> Result<String, AppError> {
        let client = self.require_logged_in_client().await?;
        let code = extract_group_invite_code(link_or_code)?;
        let res = client
            .groups()
            .join_with_invite_code(&code)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "join_with_invite_code failed", e))?;
        Ok(res.group_jid().to_string())
    }

    async fn group_info_from_link(&self, link_or_code: &str) -> Result<GroupInfoResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let code = extract_group_invite_code(link_or_code)?;
        let meta = client
            .groups()
            .get_invite_info(&code)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "get_invite_info failed", e))?;
        Ok(map_group_metadata(meta))
    }

    async fn group_participant_requests(
        &self,
        group_jid: &str,
    ) -> Result<Vec<JoinRequestEntry>, AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        let reqs = client
            .groups()
            .get_membership_requests(gjid)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "get_membership_requests failed", e))?;

        Ok(reqs
            .into_iter()
            .map(|r| JoinRequestEntry {
                jid: r.jid.to_string(),
                requested_at: r
                    .request_time
                    .and_then(|ts| DateTime::<Utc>::from_timestamp(ts as i64, 0))
                    .map(format_rfc3339_utc)
                    .unwrap_or_else(now_rfc3339),
            })
            .collect())
    }

    async fn resolve_group_requests(
        &self,
        group_jid: &str,
        participants: Vec<String>,
        approve: bool,
    ) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        let mut p_jids = Vec::with_capacity(participants.len());
        for p in participants {
            p_jids.push(to_wa_jid(&p)?);
        }
        let res = if approve {
            client
                .groups()
                .approve_membership_requests(gjid, &p_jids)
                .await
        } else {
            client
                .groups()
                .reject_membership_requests(gjid, &p_jids)
                .await
        };
        res.map(|_| ())
            .map_err(|e| map_wa_error(&self.device_id, "resolve_group_requests failed", e))
    }

    async fn leave_group(&self, group_jid: &str) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        client
            .groups()
            .leave(gjid)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "leave_group failed", e))
    }

    async fn set_group_photo(
        &self,
        group_jid: &str,
        image_bytes: Option<Bytes>,
    ) -> Result<Option<String>, AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        match image_bytes {
            Some(bytes) => {
                let resp = client
                    .groups()
                    .set_profile_picture(gjid, bytes.to_vec())
                    .await
                    .map_err(|e| map_wa_error(&self.device_id, "set_group_photo failed", e))?;
                Ok(Some(resp.id))
            }
            None => {
                client
                    .groups()
                    .remove_profile_picture(gjid)
                    .await
                    .map_err(|e| map_wa_error(&self.device_id, "remove_group_photo failed", e))?;
                Ok(None)
            }
        }
    }

    async fn set_group_name(&self, group_jid: &str, name: &str) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        let subject = GroupSubject::new(name.to_string())
            .map_err(|e| AppError::InvalidRequest(format!("invalid group name: {e}")))?;
        client
            .groups()
            .set_subject(gjid, subject)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "set_group_name failed", e))
    }

    async fn set_group_topic(&self, group_jid: &str, topic: &str) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        let desc = if topic.is_empty() {
            None
        } else {
            Some(
                GroupDescription::new(topic.to_string())
                    .map_err(|e| AppError::InvalidRequest(format!("invalid group topic: {e}")))?,
            )
        };
        client
            .groups()
            .set_description(gjid, desc, PreviousDescription::Resolve)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "set_group_topic failed", e))
    }

    async fn set_group_locked(&self, group_jid: &str, locked: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        client
            .groups()
            .set_locked(gjid, locked)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "set_group_locked failed", e))
    }

    async fn set_group_announce(&self, group_jid: &str, announce: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        client
            .groups()
            .set_announce(gjid, announce)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "set_group_announce failed", e))
    }

    async fn group_invite_link(&self, group_jid: &str, reset: bool) -> Result<String, AppError> {
        let client = self.require_logged_in_client().await?;
        let gjid = to_wa_jid(group_jid)?;
        client
            .groups()
            .get_invite_link(gjid, reset)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "get_invite_link failed", e))
    }

    async fn list_newsletters(&self) -> Result<Vec<NewsletterInfoResult>, AppError> {
        let client = self.require_logged_in_client().await?;
        let list = client
            .newsletter()
            .list_subscribed()
            .await
            .map_err(|e| map_wa_error(&self.device_id, "list_subscribed newsletters failed", e))?;
        Ok(list.into_iter().map(map_newsletter_metadata).collect())
    }

    async fn newsletter_info(
        &self,
        jid_or_invite: &str,
    ) -> Result<NewsletterInfoResult, AppError> {
        let client = self.require_logged_in_client().await?;
        let meta = if let Some(invite) = extract_newsletter_invite_code(jid_or_invite) {
            client
                .newsletter()
                .get_metadata_by_invite(&invite)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "get_metadata_by_invite failed", e))?
        } else {
            let jid = to_wa_jid(jid_or_invite)?;
            client
                .newsletter()
                .get_metadata(&jid)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "get_metadata failed", e))?
        };
        Ok(map_newsletter_metadata(meta))
    }

    async fn follow_newsletter(&self, jid: &str, follow: bool) -> Result<(), AppError> {
        let client = self.require_logged_in_client().await?;
        let njid = to_wa_jid(jid)?;
        if follow {
            client
                .newsletter()
                .join(&njid)
                .await
                .map(|_| ())
                .map_err(|e| map_wa_error(&self.device_id, "newsletter join failed", e))
        } else {
            client
                .newsletter()
                .leave(&njid)
                .await
                .map_err(|e| map_wa_error(&self.device_id, "newsletter leave failed", e))
        }
    }

    async fn newsletter_messages(
        &self,
        jid: &str,
        count: u32,
        before_server_id: Option<u64>,
    ) -> Result<Vec<NewsletterMessageResult>, AppError> {
        let client = self.require_logged_in_client().await?;
        let njid = to_wa_jid(jid)?;
        let msgs = client
            .newsletter()
            .get_messages(njid, count, before_server_id)
            .await
            .map_err(|e| map_wa_error(&self.device_id, "newsletter get_messages failed", e))?;

        Ok(msgs
            .into_iter()
            .map(|m| {
                let text = m
                    .message
                    .as_ref()
                    .and_then(|msg| msg.text_content().map(ToString::to_string));
                let reactions_count = m.reactions.iter().map(|r| r.count).sum();
                let ts = DateTime::<Utc>::from_timestamp(m.timestamp as i64, 0)
                    .map(format_rfc3339_utc)
                    .unwrap_or_else(now_rfc3339);
                NewsletterMessageResult {
                    server_id: m.server_id,
                    timestamp: ts,
                    message_type: m
                        .message_type_raw
                        .unwrap_or_else(|| format!("{:?}", m.message_type).to_lowercase()),
                    text,
                    views: m.views_count.unwrap_or(0),
                    reactions_count,
                }
            })
            .collect())
    }
}

#[derive(Clone)]
pub struct WhatsAppRustBackend {
    pool: Option<SqlitePool>,
    max_file_size: usize,
    allow_private_urls: bool,
}

impl Default for WhatsAppRustBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl WhatsAppRustBackend {
    pub fn new() -> Self {
        Self::with_options(None, DEFAULT_MAX_FILE_SIZE, false)
    }

    pub fn with_options(
        pool: Option<SqlitePool>,
        max_file_size: usize,
        allow_private_urls: bool,
    ) -> Self {
        Self {
            pool,
            max_file_size: max_file_size.max(1),
            allow_private_urls,
        }
    }
}

#[async_trait]
impl WhatsAppBackend for WhatsAppRustBackend {
    async fn create_device_client(
        &self,
        device_id: &str,
        session_db_path: &Path,
        event_tx: broadcast::Sender<BackendEvent>,
    ) -> Result<Arc<dyn DeviceClient>, AppError> {
        let client = WhatsAppRustDeviceClient::new(
            device_id.to_string(),
            session_db_path.to_path_buf(),
            event_tx,
            self.pool.clone(),
            self.max_file_size,
            self.allow_private_urls,
        )
        .await?;
        Ok(Arc::new(client))
    }
}

fn build_send_context(
    reply_message_id: Option<&str>,
    is_forwarded: bool,
    duration_secs: Option<u32>,
) -> Option<wa::ContextInfo> {
    if reply_message_id.is_none() && !is_forwarded && duration_secs.is_none() {
        return None;
    }
    let mut ctx = wa::ContextInfo::default();
    if let Some(id) = reply_message_id {
        ctx.stanza_id = Some(id.to_string());
    }
    if is_forwarded {
        ctx.is_forwarded = Some(true);
        ctx.forwarding_score = Some(1);
    }
    if let Some(dur) = duration_secs {
        ctx.expiration = Some(dur);
    }
    Some(ctx)
}

fn privacy_value_to_str(v: &PrivacyValue) -> String {
    match v {
        PrivacyValue::All => "all".to_string(),
        PrivacyValue::Contacts => "contacts".to_string(),
        PrivacyValue::None => "none".to_string(),
        PrivacyValue::ContactBlacklist => "contact_blacklist".to_string(),
        PrivacyValue::MatchLastSeen => "match_last_seen".to_string(),
        PrivacyValue::Known => "known".to_string(),
        PrivacyValue::Off => "off".to_string(),
        PrivacyValue::OnStandard => "on_standard".to_string(),
        PrivacyValue::Other(s) => s.clone(),
    }
}

fn map_group_metadata(meta: GroupMetadata) -> GroupInfoResult {
    let participant_count = meta
        .participant_count
        .map(|c| c as usize)
        .unwrap_or(meta.participants.len());
    let ephemeral_expiration = meta
        .ephemeral
        .as_ref()
        .and_then(|e| e.expiration)
        .unwrap_or(0);
    let participants = meta
        .participants
        .into_iter()
        .map(|p| {
            let is_super_admin = p.is_super_admin();
            let is_admin = p.is_admin();
            let jid_str = p
                .phone_number
                .as_ref()
                .map(ToString::to_string)
                .unwrap_or_else(|| p.jid.to_string());
            GroupParticipant {
                jid: jid_str,
                is_admin,
                is_super_admin,
                display_name: p.username.map(|u| u.to_string()),
            }
        })
        .collect();

    GroupInfoResult {
        jid: meta.id.to_string(),
        name: meta.subject.unwrap_or_default(),
        topic: meta.description,
        owner_jid: meta
            .creator_pn
            .or(meta.creator)
            .map(|j| strip_wa_ad(&j).to_string()),
        is_locked: meta.is_locked,
        is_announce: meta.is_announcement,
        is_ephemeral: meta.ephemeral.is_some(),
        ephemeral_expiration,
        participant_count,
        participants,
    }
}

fn map_participant_change(resp: ParticipantChangeResponse) -> ParticipantActionOutcome {
    ParticipantActionOutcome {
        jid: resp
            .phone_number
            .unwrap_or(resp.jid)
            .to_string(),
        status: resp
            .status
            .unwrap_or_else(|| if resp.error.is_none() { "200" } else { "400" }.to_string()),
        error: resp.error,
    }
}

fn map_newsletter_metadata(meta: NewsletterMetadata) -> NewsletterInfoResult {
    let verification = match meta.verification {
        NewsletterVerification::Verified => "verified".to_string(),
        NewsletterVerification::Unverified => "unverified".to_string(),
        NewsletterVerification::Other(s) => s,
        _ => "unknown".to_string(),
    };
    let state = match meta.state {
        NewsletterState::Active => "active".to_string(),
        NewsletterState::Suspended => "suspended".to_string(),
        NewsletterState::Geosuspended => "geosuspended".to_string(),
        NewsletterState::Other(s) => s,
        _ => "unknown".to_string(),
    };
    let role = meta.role.map(|r| match r {
        NewsletterRole::Owner => "owner".to_string(),
        NewsletterRole::Admin => "admin".to_string(),
        NewsletterRole::Subscriber => "subscriber".to_string(),
        NewsletterRole::Guest => "guest".to_string(),
        _ => "unknown".to_string(),
    });
    NewsletterInfoResult {
        jid: meta.jid.to_string(),
        name: meta.name,
        description: meta.description,
        subscriber_count: meta.subscriber_count,
        verification: Some(verification),
        invite_code: meta.invite_code,
        state: Some(state),
        role,
    }
}

fn own_device_jid(client: &Client) -> String {
    client
        .pn()
        .map(|j| j.to_non_ad_string())
        .unwrap_or_default()
}

async fn bridge_event(
    device_id: &str,
    client: &Client,
    event: &Event,
    tx: &broadcast::Sender<BackendEvent>,
    qr_cache: &RwLock<Option<CachedQr>>,
    contacts: &RwLock<HashMap<String, ContactEntry>>,
    pool: Option<&SqlitePool>,
) {
    let now = now_rfc3339();
    let device_jid = own_device_jid(client);

    match event {
        Event::PairingQrCode(qr) => {
            let secs = qr.timeout.as_secs().max(1);
            *qr_cache.write().await = Some(CachedQr {
                qr_code: qr.code.clone(),
                duration_secs: secs,
                captured_at: Instant::now(),
            });
            if let Ok(resp) = build_qr_login_response(device_id, qr.code.clone(), secs) {
                let _ = tx.send(BackendEvent::DeviceQr {
                    device_id: device_id.to_string(),
                    device_jid,
                    timestamp: now,
                    qr_code: resp.qr_code,
                    qr_image_base64: resp.qr_image_base64,
                    expires_in_secs: resp.qr_duration,
                });
            }
        }
        Event::PairingCode(pc) => {
            let _ = tx.send(BackendEvent::DevicePairCode {
                device_id: device_id.to_string(),
                device_jid,
                timestamp: now,
                pair_code: pc.code.clone(),
            });
        }
        Event::PairSuccess(pair) => {
            *qr_cache.write().await = None;
            let bare = pair.id.to_non_ad_string();
            let ad = pair.id.to_string();
            let push_name = client.push_name();
            let _ = tx.send(BackendEvent::DevicePaired {
                device_id: device_id.to_string(),
                device_jid: bare,
                ad_jid: ad,
                push_name,
                timestamp: now,
            });
        }
        Event::Connected(_) => {
            *qr_cache.write().await = None;
            let _ = tx.send(BackendEvent::DeviceConnected {
                device_id: device_id.to_string(),
                device_jid,
                timestamp: now,
            });
        }
        Event::Disconnected(disc) => {
            let _ = tx.send(BackendEvent::DeviceDisconnected {
                device_id: device_id.to_string(),
                device_jid,
                reason: format!("{:?}", disc.reason),
                timestamp: now,
            });
        }
        Event::LoggedOut(out) => {
            *qr_cache.write().await = None;
            let _ = tx.send(BackendEvent::DeviceLoggedOut {
                device_id: device_id.to_string(),
                device_jid,
                reason: format!("{:?}", out.reason),
                timestamp: now,
            });
        }
        Event::Messages(batch) => {
            for inbound in batch.iter() {
                handle_inbound_message(
                    device_id,
                    &device_jid,
                    &inbound.info,
                    &inbound.message,
                    tx,
                    contacts,
                    pool,
                )
                .await;
            }
        }
        Event::Receipt(receipt) => {
            let ack_type = receipt.r#type.as_wire_str().to_string();
            let _ = tx.send(BackendEvent::MessageAck {
                device_id: device_id.to_string(),
                device_jid,
                timestamp: format_wa_timestamp(receipt.timestamp),
                chat_id: receipt.source.chat.to_string(),
                from: receipt.source.sender.to_non_ad_string(),
                message_ids: receipt.message_ids.iter().map(ToString::to_string).collect(),
                ack_type,
            });
        }
        Event::ChatPresence(cp) => {
            let (state, media) = match cp.state {
                ChatActivity::Typing => ("composing", ""),
                ChatActivity::RecordingAudio => ("composing", "audio"),
                ChatActivity::Idle => ("paused", ""),
                _ => ("paused", ""),
            };
            let _ = tx.send(BackendEvent::ChatPresence {
                device_id: device_id.to_string(),
                device_jid,
                timestamp: now,
                chat_id: cp.source.chat.to_string(),
                from: cp.source.sender.to_non_ad_string(),
                state: state.to_string(),
                media: media.to_string(),
            });
        }
        Event::Presence(p) => {
            let unavailable = matches!(p.status, PresenceStatus::Unavailable);
            let _ = tx.send(BackendEvent::Presence {
                device_id: device_id.to_string(),
                device_jid,
                timestamp: now,
                from: p.from.to_non_ad_string(),
                unavailable,
                last_seen: p.last_seen.map(format_wa_timestamp),
            });
        }
        Event::GroupUpdate(g) => {
            let group_id = g.group_jid.to_string();
            let actor = g
                .participant_pn
                .as_ref()
                .or(g.participant.as_ref())
                .map(|j| j.to_non_ad_string());
            let ts = format_wa_timestamp(g.timestamp);
            match g.action.as_ref() {
                GroupNotificationAction::Add { participants, .. } => {
                    let _ = tx.send(BackendEvent::GroupParticipants {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        actor,
                        action: "add".to_string(),
                        participants: participants
                            .iter()
                            .map(|p| p.phone_number.as_ref().unwrap_or(&p.jid).to_string())
                            .collect(),
                    });
                }
                GroupNotificationAction::Remove { participants, .. } => {
                    let _ = tx.send(BackendEvent::GroupParticipants {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        actor,
                        action: "remove".to_string(),
                        participants: participants
                            .iter()
                            .map(|p| p.phone_number.as_ref().unwrap_or(&p.jid).to_string())
                            .collect(),
                    });
                }
                GroupNotificationAction::Promote { participants, .. } => {
                    let _ = tx.send(BackendEvent::GroupParticipants {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        actor,
                        action: "promote".to_string(),
                        participants: participants
                            .iter()
                            .map(|p| p.phone_number.as_ref().unwrap_or(&p.jid).to_string())
                            .collect(),
                    });
                }
                GroupNotificationAction::Demote { participants, .. } => {
                    let _ = tx.send(BackendEvent::GroupParticipants {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        actor,
                        action: "demote".to_string(),
                        participants: participants
                            .iter()
                            .map(|p| p.phone_number.as_ref().unwrap_or(&p.jid).to_string())
                            .collect(),
                    });
                }
                GroupNotificationAction::Subject { subject, .. } => {
                    let _ = tx.send(BackendEvent::GroupInfo {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: Some(subject.clone()),
                        topic: None,
                        locked: None,
                        announce: None,
                    });
                }
                GroupNotificationAction::Description { description, .. } => {
                    let _ = tx.send(BackendEvent::GroupInfo {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: None,
                        topic: description.clone(),
                        locked: None,
                        announce: None,
                    });
                }
                GroupNotificationAction::Locked { .. } => {
                    let _ = tx.send(BackendEvent::GroupInfo {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: None,
                        topic: None,
                        locked: Some(true),
                        announce: None,
                    });
                }
                GroupNotificationAction::Unlocked => {
                    let _ = tx.send(BackendEvent::GroupInfo {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: None,
                        topic: None,
                        locked: Some(false),
                        announce: None,
                    });
                }
                GroupNotificationAction::Announce => {
                    let _ = tx.send(BackendEvent::GroupInfo {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: None,
                        topic: None,
                        locked: None,
                        announce: Some(true),
                    });
                }
                GroupNotificationAction::NotAnnounce => {
                    let _ = tx.send(BackendEvent::GroupInfo {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: None,
                        topic: None,
                        locked: None,
                        announce: Some(false),
                    });
                }
                GroupNotificationAction::Create { .. } => {
                    let _ = tx.send(BackendEvent::GroupJoined {
                        device_id: device_id.to_string(),
                        device_jid,
                        timestamp: ts,
                        group_id,
                        name: g.notify.clone().unwrap_or_default(),
                    });
                }
                _ => {
                    debug!(group_id = %group_id, "unmapped GroupUpdate action");
                }
            }
        }
        Event::IncomingCall(call) => {
            if let CallAction::Offer {
                call_id, is_video, ..
            } = &call.action
            {
                let _ = tx.send(BackendEvent::CallOffer {
                    device_id: device_id.to_string(),
                    device_jid,
                    timestamp: call.timestamp.map(format_wa_timestamp).unwrap_or(now),
                    call_id: call_id.clone(),
                    from: call.from.to_non_ad_string(),
                    is_video: *is_video,
                });
            }
        }
        Event::NewsletterLiveUpdate(nl) => {
            let nl_jid = nl.newsletter_jid.to_string();
            for m in &nl.messages {
                let _ = tx.send(BackendEvent::NewsletterMessage {
                    device_id: device_id.to_string(),
                    device_jid: device_jid.clone(),
                    timestamp: now.clone(),
                    newsletter_id: nl_jid.clone(),
                    server_id: m.server_id,
                    body: serde_json::json!({
                        "reactions": m.reactions,
                        "forwards_count": m.forwards_count,
                    })
                    .to_string(),
                });
            }
        }
        Event::ContactUpdate(cu) => {
            let jid = cu.jid.to_non_ad_string();
            let name = cu
                .action
                .full_name
                .clone()
                .or_else(|| cu.action.first_name.clone());
            let phone = cu.jid.is_pn().then(|| cu.jid.user.to_string());
            let entry = {
                let mut guard = contacts.write().await;
                let entry = guard
                    .entry(jid.clone())
                    .and_modify(|e| {
                        if name.is_some() {
                            e.name = name.clone();
                        }
                    })
                    .or_insert_with(|| ContactEntry {
                        jid,
                        name,
                        push_name: None,
                        phone,
                    });
                entry.clone()
            };
            if let Some(p) = pool
                && let Err(err) = ContactRepo::upsert(p, device_id, &entry).await
            {
                warn!(device_id = %device_id, error = %err, "failed to persist contact update");
            }
        }
        Event::ContactRemoved(cr) => {
            let jid = cr.jid.to_non_ad_string();
            contacts.write().await.remove(&jid);
            if let Some(p) = pool
                && let Err(err) = ContactRepo::delete(p, device_id, &jid).await
            {
                warn!(device_id = %device_id, error = %err, "failed to delete contact");
            }
        }
        Event::HistorySync(lazy) => {
            if let Some(hs) = lazy.get() {
                handle_history_sync(device_id, &device_jid, hs, tx, contacts, pool).await;
            }
        }
        _ => {}
    }
}

async fn handle_inbound_message(
    device_id: &str,
    device_jid: &str,
    info: &whatsapp_rust::types::message::MessageInfo,
    msg: &wa::Message,
    tx: &broadcast::Sender<BackendEvent>,
    contacts: &RwLock<HashMap<String, ContactEntry>>,
    pool: Option<&SqlitePool>,
) {
    let chat_id = info.source.chat.to_string();
    let from = info.source.sender.to_non_ad_string();
    let from_name = info.push_name.to_string();
    let msg_ts = format_wa_timestamp(info.timestamp);

    if !from_name.is_empty() && info.source.sender.is_pn() {
        let phone = info.source.sender.user.to_string();
        let entry = {
            let mut guard = contacts.write().await;
            let entry = guard
                .entry(from.clone())
                .and_modify(|c| {
                    c.push_name = Some(from_name.clone());
                })
                .or_insert_with(|| ContactEntry {
                    jid: from.clone(),
                    name: None,
                    push_name: Some(from_name.clone()),
                    phone: Some(phone),
                });
            entry.clone()
        };
        if let Some(p) = pool
            && let Err(err) = ContactRepo::upsert(p, device_id, &entry).await
        {
            warn!(device_id = %device_id, error = %err, "failed to persist inbound contact pushname");
        }
    }

    let base = msg.get_base_message();
    if let Some(reaction) = base.reaction_message.as_option() {
        let target_id = reaction
            .key
            .as_option()
            .and_then(|k| k.id.clone())
            .unwrap_or_default();
        let target_chat = reaction
            .key
            .as_option()
            .and_then(|k| k.remote_jid.clone())
            .unwrap_or_else(|| chat_id.clone());
        let _ = tx.send(BackendEvent::MessageReaction {
            device_id: device_id.to_string(),
            device_jid: device_jid.to_string(),
            timestamp: msg_ts,
            message_id: target_id,
            chat_id: target_chat,
            from,
            emoji: reaction.text.clone().unwrap_or_default(),
            is_from_me: info.source.is_from_me,
        });
        return;
    }

    if let Some(pin) = base.pin_in_chat_message.as_option() {
        if let Some(p) = pool
            && let Some(target_id) = pin.key.as_option().and_then(|k| k.id.as_deref())
        {
            let target_chat = pin
                .key
                .as_option()
                .and_then(|k| k.remote_jid.as_deref())
                .unwrap_or(&chat_id);
            let pinned = pin.r#type != Some(wa::message::pin_in_chat_message::Type::UnpinForAll);
            if let Err(err) =
                MessageRepo::set_pinned(p, device_id, target_chat, target_id, pinned).await
            {
                warn!(device_id = %device_id, error = %err, "failed to persist inbound pin_in_chat");
            }
        }
        return;
    }

    if let Some(proto_msg) = base.protocol_message.as_option() {
        use wa::message::protocol_message::Type;
        match proto_msg.r#type {
            Some(t) if t == Type::Revoke => {
                let target_id = proto_msg
                    .key
                    .as_option()
                    .and_then(|k| k.id.clone())
                    .unwrap_or_else(|| info.id.to_string());
                let _ = tx.send(BackendEvent::MessageRevoked {
                    device_id: device_id.to_string(),
                    device_jid: device_jid.to_string(),
                    timestamp: msg_ts,
                    message_id: target_id,
                    chat_id,
                    from,
                    is_from_me: info.source.is_from_me,
                });
                return;
            }
            Some(t) if t == Type::MessageEdit => {
                let orig_id = proto_msg
                    .key
                    .as_option()
                    .and_then(|k| k.id.clone())
                    .unwrap_or_default();
                let new_body = proto_msg
                    .edited_message
                    .as_option()
                    .and_then(|m| m.text_content())
                    .unwrap_or_default()
                    .to_string();
                let _ = tx.send(BackendEvent::MessageEdited {
                    device_id: device_id.to_string(),
                    device_jid: device_jid.to_string(),
                    timestamp: msg_ts,
                    original_message_id: orig_id,
                    edit_event_id: info.id.to_string(),
                    chat_id,
                    from,
                    new_body,
                });
                return;
            }
            Some(t) if t == Type::EphemeralSetting => {
                if let Some(p) = pool {
                    let exp = proto_msg.ephemeral_expiration.unwrap_or(0);
                    if let Err(err) =
                        ChatRepo::set_ephemeral_expiration(p, device_id, &chat_id, exp).await
                    {
                        warn!(
                            device_id = %device_id,
                            error = %err,
                            "failed to persist inbound ephemeral setting"
                        );
                    }
                }
                return;
            }
            _ => {}
        }
    }

    if info.edit == EditAttribute::MessageEdit
        && let Some(edited) = msg.edited_message.as_option()
        && let Some(inner_pm) = edited
            .message
            .as_option()
            .and_then(|m| m.protocol_message.as_option())
    {
        let orig_id = inner_pm
            .key
            .as_option()
            .and_then(|k| k.id.clone())
            .unwrap_or_default();
        let new_body = inner_pm
            .edited_message
            .as_option()
            .and_then(|m| m.text_content())
            .unwrap_or_default()
            .to_string();
        let _ = tx.send(BackendEvent::MessageEdited {
            device_id: device_id.to_string(),
            device_jid: device_jid.to_string(),
            timestamp: msg_ts,
            original_message_id: orig_id,
            edit_event_id: info.id.to_string(),
            chat_id,
            from,
            new_body,
        });
        return;
    }

    let payload = extract_message_payload(
        device_id,
        device_jid,
        info,
        msg,
        msg_ts,
        chat_id,
        from,
        from_name,
    );
    let _ = tx.send(BackendEvent::Message(Box::new(payload)));
}

async fn handle_history_sync(
    device_id: &str,
    device_jid: &str,
    hs: &wa::HistorySync,
    tx: &broadcast::Sender<BackendEvent>,
    contacts: &RwLock<HashMap<String, ContactEntry>>,
    pool: Option<&SqlitePool>,
) {
    let now = now_rfc3339();
    let is_on_demand = matches!(
        hs.sync_type,
        wa::history_sync::HistorySyncType::ON_DEMAND
            | wa::history_sync::HistorySyncType::RECENT_CONVERSATIONS_ON_DEMAND
    );

    let mut contact_updates: Vec<ContactEntry> = Vec::new();
    {
        let mut map = contacts.write().await;
        for pn in &hs.pushnames {
            if let Some(id) = pn.id.as_ref() {
                let clean = strip_ad_suffix(id);
                if clean.is_empty() {
                    continue;
                }
                let phone = clean
                    .strip_suffix("@s.whatsapp.net")
                    .map(ToString::to_string);
                let push_name = pn
                    .pushname
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let entry = map
                    .entry(clean.clone())
                    .and_modify(|e| {
                        if let Some(ref p) = push_name {
                            e.push_name = Some(p.clone());
                        }
                    })
                    .or_insert_with(|| ContactEntry {
                        jid: clean,
                        name: None,
                        push_name,
                        phone,
                    });
                contact_updates.push(entry.clone());
            }
        }
        for ic in &hs.inline_contacts {
            let raw_jid = ic
                .pn_jid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    ic.lid_jid
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                });
            let Some(raw_jid) = raw_jid else {
                continue;
            };
            let clean = strip_ad_suffix(raw_jid);
            if clean.is_empty() {
                continue;
            }
            let name = ic
                .full_name
                .as_deref()
                .or(ic.first_name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let phone = clean
                .strip_suffix("@s.whatsapp.net")
                .map(ToString::to_string);
            let entry = map
                .entry(clean.clone())
                .and_modify(|e| {
                    if let Some(ref n) = name {
                        e.name = Some(n.clone());
                    }
                })
                .or_insert_with(|| ContactEntry {
                    jid: clean,
                    name,
                    push_name: None,
                    phone,
                });
            contact_updates.push(entry.clone());
        }
    }

    if let Some(p) = pool
        && !contact_updates.is_empty()
        && let Err(err) = ContactRepo::upsert_many(p, device_id, &contact_updates).await
    {
        warn!(device_id = %device_id, error = %err, "failed to persist history sync contacts");
    }

    for conv in &hs.conversations {
        let chat_jid = conv.id.trim();
        if chat_jid.is_empty() {
            continue;
        }
        let chat_name = conv
            .name
            .as_deref()
            .or(conv.display_name.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let conv_ts = conv
            .last_msg_timestamp
            .or(conv.conversation_timestamp)
            .map(format_history_timestamp)
            .unwrap_or_else(|| now.clone());

        if let Some(p) = pool {
            if let Err(err) = ChatRepo::upsert(
                p,
                UpsertChatParams {
                    jid: chat_jid.to_string(),
                    device_id: device_id.to_string(),
                    name: chat_name,
                    last_message_time: conv_ts,
                    unread_delta: 0,
                },
            )
            .await
            {
                warn!(device_id = %device_id, chat = %chat_jid, error = %err, "failed to upsert history chat");
            }
            if let Some(archived) = conv.archived
                && let Err(err) = ChatRepo::set_archived(p, device_id, chat_jid, archived).await
            {
                warn!(device_id = %device_id, chat = %chat_jid, error = %err, "failed to set history chat archived");
            }
            if let Some(pinned_ts) = conv.pinned
                && let Err(err) = ChatRepo::set_pinned(p, device_id, chat_jid, pinned_ts > 0).await
            {
                warn!(device_id = %device_id, chat = %chat_jid, error = %err, "failed to set history chat pinned");
            }
            if let Some(exp) = conv.ephemeral_expiration
                && let Err(err) =
                    ChatRepo::set_ephemeral_expiration(p, device_id, chat_jid, exp).await
            {
                warn!(device_id = %device_id, chat = %chat_jid, error = %err, "failed to set history chat ephemeral");
            }
            if let Some(unread) = conv.unread_count
                && let Err(err) =
                    ChatRepo::set_unread_count(p, device_id, chat_jid, i64::from(unread)).await
            {
                warn!(device_id = %device_id, chat = %chat_jid, error = %err, "failed to set history chat unread");
            }
        }

        for hs_msg in &conv.messages {
            let Some(wmi) = hs_msg.message.as_option() else {
                continue;
            };
            let Some(key) = wmi.key.as_option() else {
                continue;
            };
            let Some(msg_id) = key.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(msg) = wmi.message.as_option() else {
                continue;
            };

            let msg_chat_jid = key
                .remote_jid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(chat_jid)
                .to_string();
            let is_from_me = key.from_me.unwrap_or(false);
            let from = key
                .participant
                .as_deref()
                .or(wmi.participant.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(strip_ad_suffix)
                .unwrap_or_else(|| {
                    if is_from_me && !device_jid.is_empty() {
                        device_jid.to_string()
                    } else {
                        strip_ad_suffix(&msg_chat_jid)
                    }
                });
            let from_name = wmi.push_name.clone().unwrap_or_default();
            let msg_ts = wmi
                .message_timestamp
                .map(format_history_timestamp)
                .unwrap_or_else(|| now.clone());

            let base = msg.get_base_message();
            if base.reaction_message.is_set()
                || base.pin_in_chat_message.is_set()
                || base.protocol_message.is_set()
            {
                continue;
            }

            let payload = build_message_event_payload(
                device_id,
                device_jid,
                msg_id.to_string(),
                is_from_me,
                msg,
                msg_ts.clone(),
                msg_chat_jid.clone(),
                from,
                from_name,
            );

            if let Some(p) = pool {
                let context_metadata = if payload.context_metadata.is_null() {
                    String::new()
                } else {
                    payload.context_metadata.to_string()
                };
                if let Err(err) = MessageRepo::upsert_returning_inserted(
                    p,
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
                .await
                {
                    warn!(device_id = %device_id, msg_id = %msg_id, error = %err, "failed to persist history message");
                }

                for reaction in &wmi.reactions {
                    let emoji = reaction.text.clone().unwrap_or_default();
                    let r_key = reaction.key.as_option();
                    let r_from_me = r_key.and_then(|k| k.from_me).unwrap_or(false);
                    let reactor_jid = r_key
                        .and_then(|k| k.participant.as_deref().or(k.remote_jid.as_deref()))
                        .map(strip_ad_suffix)
                        .unwrap_or_else(|| {
                            if r_from_me && !device_jid.is_empty() {
                                device_jid.to_string()
                            } else {
                                strip_ad_suffix(&msg_chat_jid)
                            }
                        });
                    let r_ts = reaction
                        .sender_timestamp_ms
                        .map(|ms| format_history_timestamp(ms.max(0) as u64))
                        .unwrap_or_else(|| msg_ts.clone());
                    if let Err(err) = MessageRepo::upsert_reaction(
                        p,
                        UpsertReactionParams {
                            device_id: device_id.to_string(),
                            chat_jid: msg_chat_jid.clone(),
                            message_id: msg_id.to_string(),
                            reactor_jid,
                            emoji,
                            is_from_me: r_from_me,
                            reaction_timestamp: r_ts,
                        },
                    )
                    .await
                    {
                        warn!(device_id = %device_id, msg_id = %msg_id, error = %err, "failed to persist history reaction");
                    }
                }
            }

            if is_on_demand || pool.is_none() {
                let _ = tx.send(BackendEvent::Message(Box::new(payload)));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_message_payload(
    device_id: &str,
    device_jid: &str,
    info: &whatsapp_rust::types::message::MessageInfo,
    msg: &wa::Message,
    timestamp: String,
    chat_id: String,
    from: String,
    from_name: String,
) -> MessageEventPayload {
    build_message_event_payload(
        device_id,
        device_jid,
        info.id.to_string(),
        info.source.is_from_me,
        msg,
        timestamp,
        chat_id,
        from,
        from_name,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_message_event_payload(
    device_id: &str,
    device_jid: &str,
    msg_id: String,
    is_from_me: bool,
    msg: &wa::Message,
    timestamp: String,
    chat_id: String,
    from: String,
    from_name: String,
) -> MessageEventPayload {
    let base = msg.get_base_message();
    let mut body = base.text_content().unwrap_or_default().to_string();
    let mut media_type = String::new();
    let mut filename = String::new();
    let mut mime_type = String::new();
    let mut url = String::new();
    let mut direct_path = String::new();
    let mut media_key: Option<Vec<u8>> = None;
    let mut file_sha256: Option<Vec<u8>> = None;
    let mut file_enc_sha256: Option<Vec<u8>> = None;
    let mut file_length: i64 = 0;
    let mut reply_id: Option<String> = None;
    let mut mentioned_jids: Vec<String> = Vec::new();

    if let Some(img) = base.image_message.as_option() {
        media_type = "image".to_string();
        body = img.caption.clone().unwrap_or(body);
        mime_type = img.mimetype.clone().unwrap_or_default();
        url = img.url.clone().unwrap_or_default();
        direct_path = img.direct_path.clone().unwrap_or_default();
        media_key = img.media_key.clone();
        file_sha256 = img.file_sha256.clone();
        file_enc_sha256 = img.file_enc_sha256.clone();
        file_length = img.file_length.unwrap_or(0) as i64;
        if let Some(ctx) = img.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(vid) = base.video_message.as_option() {
        media_type = "video".to_string();
        body = vid.caption.clone().unwrap_or(body);
        mime_type = vid.mimetype.clone().unwrap_or_default();
        url = vid.url.clone().unwrap_or_default();
        direct_path = vid.direct_path.clone().unwrap_or_default();
        media_key = vid.media_key.clone();
        file_sha256 = vid.file_sha256.clone();
        file_enc_sha256 = vid.file_enc_sha256.clone();
        file_length = vid.file_length.unwrap_or(0) as i64;
        if let Some(ctx) = vid.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(aud) = base.audio_message.as_option() {
        media_type = if aud.ptt == Some(true) {
            "ptt"
        } else {
            "audio"
        }
        .to_string();
        mime_type = aud.mimetype.clone().unwrap_or_default();
        url = aud.url.clone().unwrap_or_default();
        direct_path = aud.direct_path.clone().unwrap_or_default();
        media_key = aud.media_key.clone();
        file_sha256 = aud.file_sha256.clone();
        file_enc_sha256 = aud.file_enc_sha256.clone();
        file_length = aud.file_length.unwrap_or(0) as i64;
        if let Some(ctx) = aud.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(doc) = base.document_message.as_option() {
        media_type = "document".to_string();
        body = doc.caption.clone().unwrap_or(body);
        filename = doc.file_name.clone().unwrap_or_default();
        mime_type = doc.mimetype.clone().unwrap_or_default();
        url = doc.url.clone().unwrap_or_default();
        direct_path = doc.direct_path.clone().unwrap_or_default();
        media_key = doc.media_key.clone();
        file_sha256 = doc.file_sha256.clone();
        file_enc_sha256 = doc.file_enc_sha256.clone();
        file_length = doc.file_length.unwrap_or(0) as i64;
        if let Some(ctx) = doc.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(stk) = base.sticker_message.as_option() {
        media_type = "sticker".to_string();
        mime_type = stk.mimetype.clone().unwrap_or_default();
        url = stk.url.clone().unwrap_or_default();
        direct_path = stk.direct_path.clone().unwrap_or_default();
        media_key = stk.media_key.clone();
        file_sha256 = stk.file_sha256.clone();
        file_enc_sha256 = stk.file_enc_sha256.clone();
        file_length = stk.file_length.unwrap_or(0) as i64;
        if let Some(ctx) = stk.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(loc) = base.location_message.as_option() {
        media_type = "location".to_string();
        body = format!(
            "{},{}",
            loc.degrees_latitude.unwrap_or_default(),
            loc.degrees_longitude.unwrap_or_default()
        );
        if let Some(ctx) = loc.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(contact) = base.contact_message.as_option() {
        media_type = "contact".to_string();
        body = contact.display_name.clone().unwrap_or_default();
        if let Some(ctx) = contact.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(poll) = base
        .poll_creation_message
        .as_option()
        .or_else(|| base.poll_creation_message_v2.as_option())
        .or_else(|| base.poll_creation_message_v3.as_option())
    {
        media_type = "poll".to_string();
        body = poll.name.clone().unwrap_or_default();
        if let Some(ctx) = poll.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(inter) = base.interactive_message.as_option() {
        if body.is_empty()
            && let Some(b) = inter.body.as_option().and_then(|b| b.text.as_deref())
        {
            body = b.to_string();
        }
        if let Some(ctx) = inter.context_info.as_option() {
            reply_id = ctx.stanza_id.clone();
            mentioned_jids = ctx.mentioned_jid.clone();
        }
    } else if let Some(ext) = base.extended_text_message.as_option()
        && let Some(ctx) = ext.context_info.as_option()
    {
        reply_id = ctx.stanza_id.clone();
        mentioned_jids = ctx.mentioned_jid.clone();
    }

    let context_metadata = if reply_id.is_some() || !mentioned_jids.is_empty() {
        serde_json::json!({
            "reply_message_id": reply_id,
            "mentions": mentioned_jids,
        })
    } else {
        serde_json::Value::Null
    };

    MessageEventPayload {
        device_id: device_id.to_string(),
        device_jid: device_jid.to_string(),
        timestamp,
        id: msg_id,
        chat_id,
        from,
        from_name,
        is_from_me,
        body,
        media_type,
        filename,
        mime_type,
        url,
        direct_path,
        media_key,
        file_sha256,
        file_enc_sha256,
        file_length,
        context_metadata,
    }
}

fn cached_qr_is_valid(cached: &CachedQr) -> bool {
    let valid_secs = cached.duration_secs.saturating_sub(2).max(1);
    cached.captured_at.elapsed() < Duration::from_secs(valid_secs)
}

fn parse_message_id(id: &str) -> Result<MessageId, AppError> {
    MessageId::new(id)
        .map_err(|e| AppError::InvalidRequest(format!("invalid message_id '{id}': {e}")))
}

fn parse_optional_participant(participant: Option<&str>) -> Result<Option<Jid>, AppError> {
    participant
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(to_wa_jid)
        .transpose()
}

struct StoredMediaDownloadable {
    direct_path: Option<String>,
    static_url: Option<String>,
    media_key: Option<Vec<u8>>,
    file_sha256: Option<Vec<u8>>,
    file_enc_sha256: Option<Vec<u8>>,
    file_length: Option<u64>,
    media_type: MediaType,
}

impl Downloadable for StoredMediaDownloadable {
    fn direct_path(&self) -> Option<&str> {
        self.direct_path.as_deref()
    }
    fn media_key(&self) -> Option<&[u8]> {
        self.media_key.as_deref()
    }
    fn file_enc_sha256(&self) -> Option<&[u8]> {
        self.file_enc_sha256.as_deref()
    }
    fn file_sha256(&self) -> Option<&[u8]> {
        self.file_sha256.as_deref()
    }
    fn file_length(&self) -> Option<u64> {
        self.file_length
    }
    fn app_info(&self) -> MediaType {
        self.media_type
    }
    fn static_url(&self) -> Option<&str> {
        self.static_url.as_deref()
    }
    fn requires_encrypted_hash(&self) -> bool {
        self.file_enc_sha256.is_some()
    }
}

struct PreparedImage {
    bytes: Vec<u8>,
    mime_type: String,
    width: Option<u32>,
    height: Option<u32>,
    jpeg_thumbnail: Option<Vec<u8>>,
}

fn compress_image_if_applicable(data: &[u8], mime_type: &str) -> PreparedImage {
    if mime_type.eq_ignore_ascii_case("image/gif")
        || data.starts_with(b"GIF87a")
        || data.starts_with(b"GIF89a")
    {
        return PreparedImage {
            bytes: data.to_vec(),
            mime_type: mime_type.to_string(),
            width: None,
            height: None,
            jpeg_thumbnail: None,
        };
    }

    let Ok(decoded) = image::load_from_memory(data) else {
        return PreparedImage {
            bytes: data.to_vec(),
            mime_type: mime_type.to_string(),
            width: None,
            height: None,
            jpeg_thumbnail: None,
        };
    };

    let (orig_w, orig_h) = (decoded.width(), decoded.height());
    let resized = if orig_w > 1600 || orig_h > 1600 {
        decoded.resize(1600, 1600, FilterType::Lanczos3)
    } else {
        decoded
    };
    let (new_w, new_h) = (resized.width(), resized.height());

    let mut jpeg_buf = Vec::new();
    let rgb = resized.to_rgb8();
    let encoded_ok = JpegEncoder::new_with_quality(&mut jpeg_buf, 82)
        .write_image(rgb.as_raw(), new_w, new_h, image::ExtendedColorType::Rgb8)
        .is_ok();

    let (final_bytes, final_mime, final_w, final_h) =
        if encoded_ok && !jpeg_buf.is_empty() && jpeg_buf.len() < data.len() {
            (jpeg_buf, "image/jpeg".to_string(), new_w, new_h)
        } else {
            (data.to_vec(), mime_type.to_string(), orig_w, orig_h)
        };

    let thumb = resized.thumbnail(320, 320);
    let thumb_rgb = thumb.to_rgb8();
    let mut thumb_buf = Vec::new();
    let jpeg_thumbnail = JpegEncoder::new_with_quality(&mut thumb_buf, 75)
        .write_image(
            thumb_rgb.as_raw(),
            thumb.width(),
            thumb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .ok()
        .filter(|()| !thumb_buf.is_empty())
        .map(|()| thumb_buf);

    PreparedImage {
        bytes: final_bytes,
        mime_type: final_mime,
        width: Some(final_w),
        height: Some(final_h),
        jpeg_thumbnail,
    }
}

fn validate_poll_options(options: &[String], selectable_count: u32) -> Result<Vec<String>, AppError> {
    let mut trimmed = Vec::with_capacity(options.len());
    let mut seen = HashSet::with_capacity(options.len());
    for raw in options {
        let opt = raw.trim();
        if opt.is_empty() {
            return Err(AppError::InvalidRequest(
                "poll options must not be empty".to_string(),
            ));
        }
        if !seen.insert(opt.to_string()) {
            return Err(AppError::InvalidRequest(format!(
                "duplicate poll option: {opt}"
            )));
        }
        trimmed.push(opt.to_string());
    }
    if trimmed.len() < 2 || trimmed.len() > 12 {
        return Err(AppError::InvalidRequest(
            "poll must contain between 2 and 12 options".to_string(),
        ));
    }
    if selectable_count < 1 || selectable_count > trimmed.len() as u32 {
        return Err(AppError::InvalidRequest(format!(
            "max_answer must be between 1 and {} (got {selectable_count})",
            trimmed.len()
        )));
    }
    Ok(trimmed)
}

fn build_custom_poll_message(
    question: &str,
    options: &[String],
    selectable_count: u32,
) -> wa::Message {
    let mut secret = Vec::with_capacity(32);
    secret.extend_from_slice(Uuid::new_v4().as_bytes());
    secret.extend_from_slice(Uuid::new_v4().as_bytes());

    let mut poll = wa::message::PollCreationMessage::default();
    poll.name = Some(question.to_string());
    poll.options = options
        .iter()
        .map(|name| {
            let mut opt = wa::message::poll_creation_message::Option::default();
            opt.option_name = Some(name.clone());
            opt
        })
        .collect();
    poll.selectable_options_count = Some(selectable_count);
    poll.poll_content_type = Some(wa::message::PollContentType::TEXT);

    let mut msg = wa::Message::default();
    msg.message_context_info = MessageField::some({
        let mut mci = wa::MessageContextInfo::default();
        mci.message_secret = Some(secret);
        mci
    });
    if selectable_count == 1 {
        msg.poll_creation_message_v3 = MessageField::some(poll);
    } else {
        msg.poll_creation_message = MessageField::some(poll);
    }
    msg
}

async fn fetch_bounded_url(
    raw_url: &str,
    max_bytes: usize,
    timeout: Duration,
    allow_private_urls: bool,
) -> Result<(Vec<u8>, Option<String>), AppError> {
    let validated = validate_outbound_url(raw_url, allow_private_urls).await?;
    let client = reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&validated.host, &validated.resolved_addrs)
        .build()
        .map_err(|e| AppError::Internal(format!("failed to build HTTP client: {e}")))?;

    let mut resp = client
        .get(validated.url)
        .send()
        .await
        .map_err(|e| AppError::InvalidRequest(format!("failed to fetch remote URL: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::InvalidRequest(format!(
            "remote URL returned HTTP {}",
            resp.status().as_u16()
        )));
    }

    if let Some(len) = resp.content_length()
        && len as usize > max_bytes
    {
        return Err(AppError::PayloadTooLarge(format!(
            "remote resource exceeds limit ({max_bytes} bytes)"
        )));
    }

    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty());

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| AppError::InvalidRequest(format!("failed reading remote response: {e}")))?
    {
        if buf.len() + chunk.len() > max_bytes {
            return Err(AppError::PayloadTooLarge(format!(
                "remote resource exceeds limit ({max_bytes} bytes)"
            )));
        }
        buf.extend_from_slice(&chunk);
    }

    Ok((buf, content_type))
}

struct LinkPreview {
    title: Option<String>,
    description: Option<String>,
    jpeg_thumbnail: Option<Vec<u8>>,
}

struct ParsedOg {
    title: Option<String>,
    description: Option<String>,
    image_url: Option<String>,
}

async fn fetch_link_preview(raw_url: &str, allow_private_urls: bool) -> Option<LinkPreview> {
    let base_url = reqwest::Url::parse(raw_url.trim()).ok()?;
    let (html_bytes, content_type) = fetch_bounded_url(
        raw_url,
        256 * 1024,
        Duration::from_secs(5),
        allow_private_urls,
    )
    .await
    .ok()?;
    if let Some(ct) = content_type.as_deref()
        && !ct.contains("html")
        && !ct.contains("xml")
        && !ct.starts_with("text/")
    {
        return None;
    }
    let html = String::from_utf8_lossy(&html_bytes);
    let parsed = parse_opengraph_html(&html, &base_url);

    let jpeg_thumbnail = if let Some(ref img_url) = parsed.image_url {
        match fetch_bounded_url(img_url, 64 * 1024, Duration::from_secs(5), allow_private_urls)
            .await
        {
            Ok((img_bytes, _)) if !img_bytes.is_empty() => {
                if img_bytes.starts_with(&[0xff, 0xd8]) {
                    Some(img_bytes)
                } else if let Ok(img) = image::load_from_memory(&img_bytes) {
                    let thumb = img.thumbnail(320, 320);
                    let rgb = thumb.to_rgb8();
                    let mut buf = Vec::new();
                    JpegEncoder::new_with_quality(&mut buf, 75)
                        .write_image(
                            rgb.as_raw(),
                            thumb.width(),
                            thumb.height(),
                            image::ExtendedColorType::Rgb8,
                        )
                        .ok()
                        .filter(|()| !buf.is_empty() && buf.len() <= 64 * 1024)
                        .map(|()| buf)
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        None
    };

    if parsed.title.is_none() && parsed.description.is_none() && jpeg_thumbnail.is_none() {
        return None;
    }

    Some(LinkPreview {
        title: parsed.title,
        description: parsed.description,
        jpeg_thumbnail,
    })
}

fn parse_opengraph_html(html: &str, base_url: &reqwest::Url) -> ParsedOg {
    let lower = html.to_ascii_lowercase();
    let mut og_title: Option<String> = None;
    let mut og_desc: Option<String> = None;
    let mut meta_desc: Option<String> = None;
    let mut og_image: Option<String> = None;

    let mut pos = 0;
    while let Some(rel_start) = lower[pos..].find("<meta") {
        let start = pos + rel_start;
        let Some(rel_end) = lower[start..].find('>') else {
            break;
        };
        let end = start + rel_end + 1;
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        pos = end;

        let key = extract_html_attr(tag, tag_lower, "property")
            .or_else(|| extract_html_attr(tag, tag_lower, "name"))
            .map(|s| s.trim().to_ascii_lowercase());
        let val = extract_html_attr(tag, tag_lower, "content")
            .map(|s| decode_html_entities(s.trim()))
            .filter(|s| !s.is_empty());

        if let (Some(k), Some(v)) = (key, val) {
            match k.as_str() {
                "og:title" | "twitter:title" if og_title.is_none() => og_title = Some(v),
                "og:description" | "twitter:description" if og_desc.is_none() => og_desc = Some(v),
                "description" if meta_desc.is_none() => meta_desc = Some(v),
                "og:image" | "twitter:image" if og_image.is_none() => {
                    if let Ok(resolved) = base_url.join(&v) {
                        og_image = Some(resolved.to_string());
                    }
                }
                _ => {}
            }
        }
    }

    let title = og_title.or_else(|| {
        let t_start = lower.find("<title")?;
        let gt = lower[t_start..].find('>')?;
        let body_start = t_start + gt + 1;
        let t_end = lower[body_start..].find("</title>")?;
        let raw = decode_html_entities(html[body_start..body_start + t_end].trim());
        (!raw.is_empty()).then_some(raw)
    });

    ParsedOg {
        title,
        description: og_desc.or(meta_desc),
        image_url: og_image,
    }
}

fn extract_html_attr<'a>(tag: &'a str, tag_lower: &str, attr: &str) -> Option<&'a str> {
    let bytes = tag_lower.as_bytes();
    let mut search_from = 0;
    while let Some(rel) = tag_lower[search_from..].find(attr) {
        let idx = search_from + rel;
        let prev_ok = idx == 0 || bytes[idx - 1].is_ascii_whitespace();
        let after_idx = idx + attr.len();
        if !prev_ok {
            search_from = after_idx;
            continue;
        }
        let rest_lower = &tag_lower[after_idx..];
        let trimmed = rest_lower.trim_start();
        if !trimmed.starts_with('=') {
            search_from = after_idx;
            continue;
        }
        let eq_offset = after_idx + (rest_lower.len() - trimmed.len()) + 1;
        let after_eq = &tag[eq_offset..];
        let trimmed_val = after_eq.trim_start();
        let val_start = eq_offset + (after_eq.len() - trimmed_val.len());
        if let Some(quote) = trimmed_val.chars().next().filter(|c| *c == '"' || *c == '\'') {
            let inner_start = val_start + 1;
            let inner_end = tag[inner_start..].find(quote)? + inner_start;
            return Some(&tag[inner_start..inner_end]);
        } else {
            let end = trimmed_val
                .find(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
                .unwrap_or(trimmed_val.len());
            return Some(&tag[val_start..val_start + end]);
        }
    }
    None
}

fn decode_html_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn phones_match(returned_user: &str, query_user: &str) -> bool {
    if returned_user == query_user {
        return true;
    }
    if returned_user.len() >= 8
        && query_user.len() >= 8
        && returned_user.bytes().all(|b| b.is_ascii_digit())
        && query_user.bytes().all(|b| b.is_ascii_digit())
    {
        return returned_user[returned_user.len() - 8..]
            == query_user[query_user.len() - 8..];
    }
    false
}

fn map_wa_error<E>(device_id: &str, context: &str, err: E) -> AppError
where
    E: std::error::Error + 'static,
{
    if let Some(rej) = err.server_rejection() {
        let detail = if rej.text.is_empty() {
            format!("{context}: protocol error {}", rej.code)
        } else {
            format!("{context}: {} ({})", rej.text, rej.code)
        };
        return match rej.code {
            404 | 410 => AppError::NotFound(detail),
            400 => AppError::InvalidRequest(detail),
            _ => AppError::Internal(detail),
        };
    }

    if let Some(status) = err.http_status() {
        return match status {
            404 | 410 => AppError::NotFound(format!("{context}: {err}")),
            400 => AppError::InvalidRequest(format!("{context}: {err}")),
            _ => AppError::Internal(format!("{context}: {err}")),
        };
    }

    for cause in err.sources() {
        if matches!(
            cause.downcast_ref::<whatsapp_rust::ClientError>(),
            Some(whatsapp_rust::ClientError::NotLoggedIn)
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::send::SendError>(),
            Some(whatsapp_rust::send::SendError::NotLoggedIn)
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::PollError>(),
            Some(whatsapp_rust::features::PollError::NotLoggedIn)
        ) {
            return AppError::DeviceNotLoggedIn(device_id.to_string());
        }

        if let Some(policy) = cause.downcast_ref::<whatsapp_rust::download::DownloadPolicyError>()
        {
            return match policy {
                whatsapp_rust::download::DownloadPolicyError::LimitExceeded { .. }
                | whatsapp_rust::download::DownloadPolicyError::MemoryBudgetExceeded { .. } => {
                    AppError::PayloadTooLarge(format!("{context}: {err}"))
                }
                _ => AppError::InvalidRequest(format!("{context}: {err}")),
            };
        }

        if cause.is::<whatsapp_rust::download::DownloadPreparationError>()
            || cause.is::<whatsapp_rust::MessageRefError>()
            || cause.is::<whatsapp_rust::InvalidMessageSecret>()
        {
            return AppError::InvalidRequest(format!("{context}: {err}"));
        }

        if matches!(
            cause.downcast_ref::<whatsapp_rust::features::NewsletterError>(),
            Some(whatsapp_rust::features::NewsletterError::NotFound(_))
        ) {
            return AppError::NotFound(format!("{context}: {err}"));
        }

        if matches!(
            cause.downcast_ref::<whatsapp_rust::send::SendError>(),
            Some(whatsapp_rust::send::SendError::InvalidRequest(_))
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::PollError>(),
            Some(whatsapp_rust::features::PollError::InvalidPoll(_))
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::GroupError>(),
            Some(
                whatsapp_rust::features::GroupError::InvalidRequest(_)
                    | whatsapp_rust::features::GroupError::EmptyPicture
            )
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::NewsletterError>(),
            Some(
                whatsapp_rust::features::NewsletterError::InvalidRequest(_)
                    | whatsapp_rust::features::NewsletterError::EmptyPicture
            )
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::ContactError>(),
            Some(whatsapp_rust::features::ContactError::InvalidJid(_))
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::AppStateError>(),
            Some(whatsapp_rust::features::AppStateError::InvalidRequest(_))
        ) || matches!(
            cause.downcast_ref::<whatsapp_rust::features::ProfileError>(),
            Some(
                whatsapp_rust::features::ProfileError::InvalidArgument(_)
                    | whatsapp_rust::features::ProfileError::EmptyPicture
            )
        ) {
            return AppError::InvalidRequest(format!("{context}: {err}"));
        }
    }

    AppError::Internal(format!("{context}: {err}"))
}

fn format_wa_timestamp(ts: whatsapp_rust::Timestamp) -> String {
    chrono::DateTime::from_timestamp_millis(ts.as_millis())
        .map(format_rfc3339_utc)
        .unwrap_or_else(now_rfc3339)
}

fn format_history_timestamp(raw: u64) -> String {
    let dt = if raw > 1_000_000_000_000 {
        chrono::DateTime::from_timestamp_millis(raw as i64)
    } else {
        chrono::DateTime::from_timestamp(raw as i64, 0)
    };
    dt.map(format_rfc3339_utc).unwrap_or_else(now_rfc3339)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use rust_wa_core::db::pool::create_in_memory_pool;
    use rust_wa_core::domain::ChatMessagesFilter;
    use whatsapp_rust::features::{GroupEphemeralSettings, GroupParticipant as WaGroupParticipant};
    use whatsapp_rust::wacore::types::message::{AddressingMode, MessageSource};

    fn test_message_info(id: &str, chat: &str, sender: &str, from_me: bool) -> whatsapp_rust::types::message::MessageInfo {
        whatsapp_rust::types::message::MessageInfo {
            id: id.into(),
            source: MessageSource {
                chat: chat.parse().expect("chat jid"),
                sender: sender.parse().expect("sender jid"),
                is_from_me: from_me,
                ..Default::default()
            },
            push_name: "Alice".into(),
            timestamp: whatsapp_rust::Timestamp::from_secs(1_765_000_000).expect("ts"),
            ..Default::default()
        }
    }

    #[test]
    fn extract_message_payload_covers_media_location_contact_poll_v3_interactive_and_context() {
        let info = test_message_info("M1", "628111@s.whatsapp.net", "628111@s.whatsapp.net", false);

        // 1. Location with context_info
        let mut loc_msg = wa::Message::default();
        let mut loc = wa::message::LocationMessage::default();
        loc.degrees_latitude = Some(-6.2);
        loc.degrees_longitude = Some(106.8);
        loc.context_info = MessageField::some({
            let mut ctx = wa::ContextInfo::default();
            ctx.stanza_id = Some("ORIG-LOC".to_string());
            ctx.mentioned_jid = vec!["628222@s.whatsapp.net".to_string()];
            ctx
        });
        loc_msg.location_message = MessageField::some(loc);
        let p_loc = extract_message_payload(
            "dev1",
            "628000@s.whatsapp.net",
            &info,
            &loc_msg,
            "2026-12-15T12:00:00Z".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "Alice".to_string(),
        );
        assert_eq!(p_loc.media_type, "location");
        assert_eq!(p_loc.body, "-6.2,106.8");
        assert_eq!(p_loc.context_metadata["reply_message_id"], "ORIG-LOC");

        // 2. Contact with context_info
        let mut c_msg = wa::Message::default();
        let mut contact = wa::message::ContactMessage::default();
        contact.display_name = Some("Bob".to_string());
        contact.context_info = MessageField::some({
            let mut ctx = wa::ContextInfo::default();
            ctx.stanza_id = Some("ORIG-CTC".to_string());
            ctx
        });
        c_msg.contact_message = MessageField::some(contact);
        let p_c = extract_message_payload(
            "dev1",
            "628000@s.whatsapp.net",
            &info,
            &c_msg,
            "2026-12-15T12:00:00Z".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "Alice".to_string(),
        );
        assert_eq!(p_c.media_type, "contact");
        assert_eq!(p_c.body, "Bob");
        assert_eq!(p_c.context_metadata["reply_message_id"], "ORIG-CTC");

        // 3. Poll v3 with context_info
        let mut poll_msg = wa::Message::default();
        let mut poll = wa::message::PollCreationMessage::default();
        poll.name = Some("Lunch?".to_string());
        poll.context_info = MessageField::some({
            let mut ctx = wa::ContextInfo::default();
            ctx.stanza_id = Some("ORIG-POLL".to_string());
            ctx
        });
        poll_msg.poll_creation_message_v3 = MessageField::some(poll);
        let p_poll = extract_message_payload(
            "dev1",
            "628000@s.whatsapp.net",
            &info,
            &poll_msg,
            "2026-12-15T12:00:00Z".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "Alice".to_string(),
        );
        assert_eq!(p_poll.media_type, "poll");
        assert_eq!(p_poll.body, "Lunch?");
        assert_eq!(p_poll.context_metadata["reply_message_id"], "ORIG-POLL");

        // 4. Interactive with context_info
        let mut inter_msg = wa::Message::default();
        let mut inter = wa::message::InteractiveMessage::default();
        inter.body = MessageField::some({
            let mut b = wa::message::interactive_message::Body::default();
            b.text = Some("Choose one".to_string());
            b
        });
        inter.context_info = MessageField::some({
            let mut ctx = wa::ContextInfo::default();
            ctx.stanza_id = Some("ORIG-INT".to_string());
            ctx
        });
        inter_msg.interactive_message = MessageField::some(inter);
        let p_inter = extract_message_payload(
            "dev1",
            "628000@s.whatsapp.net",
            &info,
            &inter_msg,
            "2026-12-15T12:00:00Z".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "628111@s.whatsapp.net".to_string(),
            "Alice".to_string(),
        );
        assert_eq!(p_inter.body, "Choose one");
        assert_eq!(p_inter.context_metadata["reply_message_id"], "ORIG-INT");
    }

    #[test]
    fn custom_poll_builder_and_validation() {
        assert!(validate_poll_options(&["OnlyOne".to_string()], 1).is_err());
        assert!(
            validate_poll_options(&["A".to_string(), " A ".to_string()], 1).is_err(),
            "duplicate trimmed options must be rejected"
        );
        assert!(validate_poll_options(&["A".to_string(), "B".to_string()], 3).is_err());

        let single = build_custom_poll_message("Q?", &["A".to_string(), "B".to_string()], 1);
        assert!(single.poll_creation_message_v3.is_set());
        assert!(!single.poll_creation_message.is_set());
        assert_eq!(
            single
                .message_context_info
                .as_option()
                .and_then(|c| c.message_secret.as_ref())
                .map(Vec::len),
            Some(32)
        );

        let multi = build_custom_poll_message("Q?", &["A".to_string(), "B".to_string()], 2);
        assert!(multi.poll_creation_message.is_set());
        assert!(!multi.poll_creation_message_v3.is_set());
    }

    #[test]
    fn compress_image_resizes_large_images_skips_gif_and_handles_invalid_bytes() {
        // Large noisy PNG > 1600px wide
        let mut raw_img = image::RgbaImage::new(2000, 1000);
        for (x, y, px) in raw_img.enumerate_pixels_mut() {
            *px = image::Rgba([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8, 255]);
        }
        let mut png_bytes = Vec::new();
        image::DynamicImage::ImageRgba8(raw_img)
            .write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .expect("encode png");

        let prepared = compress_image_if_applicable(&png_bytes, "image/png");
        assert_eq!(prepared.mime_type, "image/jpeg");
        assert_eq!(prepared.width, Some(1600));
        assert_eq!(prepared.height, Some(800));
        assert!(prepared.bytes.len() < png_bytes.len());
        let thumb = prepared.jpeg_thumbnail.expect("thumbnail");
        assert!(thumb.starts_with(&[0xff, 0xd8]));

        // GIF is never re-encoded
        let gif_bytes = b"GIF89a\x01\x00\x01\x00\x80\x00\x00\xff\xff\xff\x00\x00\x00!\xf9\x04\x01\x00\x00\x00\x00,\x00\x00\x00\x00\x01\x00\x01\x00\x00\x02\x02D\x01\x00;";
        let gif_out = compress_image_if_applicable(gif_bytes, "image/gif");
        assert_eq!(gif_out.bytes, gif_bytes);
        assert_eq!(gif_out.mime_type, "image/gif");

        // Invalid bytes fall back safely
        let bad = b"not-an-image";
        let bad_out = compress_image_if_applicable(bad, "image/png");
        assert_eq!(bad_out.bytes, bad);
        assert_eq!(bad_out.mime_type, "image/png");
        assert_eq!(bad_out.width, None);
    }

    #[test]
    fn parse_opengraph_extracts_tags_and_entities() {
        let base = reqwest::Url::parse("https://example.com/posts/1").unwrap();
        let html = r#"
        <html><head>
            <title>Fallback Title</title>
            <meta content="Hello &amp; Welcome" property="og:title" />
            <meta name="description" content="Meta desc" />
            <meta property="og:image" content="/assets/thumb.png" />
        </head></html>
        "#;
        let parsed = parse_opengraph_html(html, &base);
        assert_eq!(parsed.title.as_deref(), Some("Hello & Welcome"));
        assert_eq!(parsed.description.as_deref(), Some("Meta desc"));
        assert_eq!(
            parsed.image_url.as_deref(),
            Some("https://example.com/assets/thumb.png")
        );
    }

    #[test]
    fn map_group_and_newsletter_metadata_and_helpers() {
        let mut g = GroupMetadata::new("120363000000000001@g.us".parse().unwrap());
        g.subject = Some("Devs".to_string());
        g.description = Some("Rust chat".to_string());
        g.creator = Some("628111:1@s.whatsapp.net".parse().unwrap());
        g.is_locked = true;
        g.is_announcement = true;
        g.ephemeral = Some(GroupEphemeralSettings {
            expiration: Some(86400),
            trigger: None,
        });
        g.participant_count = Some(2);
        let mut gp = WaGroupParticipant::new("628111@s.whatsapp.net".parse().unwrap());
        gp.phone_number = Some("628111@s.whatsapp.net".parse().unwrap());
        g.participants = vec![gp];
        g.addressing_mode = AddressingMode::Pn;
        let mapped_g = map_group_metadata(g);
        assert_eq!(mapped_g.name, "Devs");
        assert_eq!(mapped_g.owner_jid.as_deref(), Some("628111@s.whatsapp.net"));
        assert!(mapped_g.is_locked);
        assert!(mapped_g.is_announce);
        assert_eq!(mapped_g.ephemeral_expiration, 86400);

        let nl = NewsletterMetadata::builder()
            .jid("120363000000000002@newsletter".parse().unwrap())
            .name("News".to_string())
            .description("Updates".to_string())
            .subscriber_count(100)
            .verification(NewsletterVerification::Verified)
            .invite_code("inv".to_string())
            .state(NewsletterState::Active)
            .role(NewsletterRole::Admin)
            .build();
        let mapped_nl = map_newsletter_metadata(nl);
        assert_eq!(mapped_nl.verification.as_deref(), Some("verified"));
        assert_eq!(mapped_nl.state.as_deref(), Some("active"));
        assert_eq!(mapped_nl.role.as_deref(), Some("admin"));

        assert!(phones_match("551187654321", "5511987654321"));
        assert!(phones_match("541112345678", "5491112345678"));
        assert!(!phones_match("12345", "12345678"));

        let valid_qr = CachedQr {
            qr_code: "qr".to_string(),
            duration_secs: 60,
            captured_at: Instant::now(),
        };
        assert!(cached_qr_is_valid(&valid_qr));
        let expired_qr = CachedQr {
            qr_code: "qr".to_string(),
            duration_secs: 3,
            captured_at: Instant::now() - Duration::from_secs(2),
        };
        assert!(!cached_qr_is_valid(&expired_qr));

        let not_logged = map_wa_error(
            "d1",
            "op",
            whatsapp_rust::send::SendError::NotLoggedIn,
        );
        assert!(matches!(not_logged, AppError::DeviceNotLoggedIn(_)));
        let invalid_poll = map_wa_error(
            "d1",
            "op",
            whatsapp_rust::features::PollError::InvalidPoll("bad".to_string()),
        );
        assert!(matches!(invalid_poll, AppError::InvalidRequest(_)));
        let not_found_nl = map_wa_error(
            "d1",
            "op",
            whatsapp_rust::features::NewsletterError::NotFound(
                "120363000000000002@newsletter".parse().unwrap(),
            ),
        );
        assert!(matches!(not_found_nl, AppError::NotFound(_)));
    }

    #[tokio::test]
    async fn history_sync_and_inbound_pin_ephemeral_persist_correctly() {
        let pool = create_in_memory_pool().await.expect("pool");
        let (tx, mut rx) = broadcast::channel(64);
        let contacts = RwLock::new(HashMap::new());

        // 1. InitialBootstrap HistorySync persists chat/messages/reactions/contacts WITHOUT emitting BackendEvent::Message
        let mut hs_boot = wa::HistorySync::default();
        hs_boot.sync_type = wa::history_sync::HistorySyncType::INITIAL_BOOTSTRAP;
        hs_boot.pushnames.push({
            let mut p = wa::Pushname::default();
            p.id = Some("628111:1@s.whatsapp.net".to_string());
            p.pushname = Some("Alice".to_string());
            p
        });
        hs_boot.inline_contacts.push({
            let mut ic = wa::InlineContact::default();
            ic.pn_jid = Some("628222@s.whatsapp.net".to_string());
            ic.full_name = Some("Bob".to_string());
            ic
        });
        let mut conv = wa::Conversation::default();
        conv.id = "628111@s.whatsapp.net".to_string();
        conv.name = Some("Alice Chat".to_string());
        conv.archived = Some(true);
        conv.pinned = Some(1700000000);
        conv.ephemeral_expiration = Some(86400);
        conv.unread_count = Some(3);
        conv.last_msg_timestamp = Some(1765000000);

        let mut wmi = wa::WebMessageInfo::default();
        wmi.key = MessageField::some({
            let mut k = wa::MessageKey::default();
            k.remote_jid = Some("628111@s.whatsapp.net".to_string());
            k.from_me = Some(false);
            k.id = Some("HIST-1".to_string());
            k
        });
        wmi.message_timestamp = Some(1765000000);
        wmi.push_name = Some("Alice".to_string());
        wmi.message = MessageField::some(wa::Message::text("From history"));
        wmi.reactions.push({
            let mut r = wa::Reaction::default();
            r.text = Some("🔥".to_string());
            r.sender_timestamp_ms = Some(1765000005000);
            r.key = MessageField::some({
                let mut k = wa::MessageKey::default();
                k.remote_jid = Some("628111@s.whatsapp.net".to_string());
                k.from_me = Some(true);
                k
            });
            r
        });
        conv.messages.push({
            let mut hm = wa::HistorySyncMsg::default();
            hm.message = MessageField::some(wmi);
            hm
        });
        hs_boot.conversations.push(conv);

        handle_history_sync(
            "dev1",
            "628000@s.whatsapp.net",
            &hs_boot,
            &tx,
            &contacts,
            Some(&pool),
        )
        .await;

        assert!(
            rx.try_recv().is_err(),
            "InitialBootstrap must not emit BackendEvent::Message"
        );
        let chat = ChatRepo::get_optional(&pool, "dev1", "628111@s.whatsapp.net")
            .await
            .unwrap()
            .expect("chat persisted");
        assert!(chat.archived);
        assert!(chat.pinned);
        assert_eq!(chat.ephemeral_expiration, 86400);
        assert_eq!(chat.unread_count, 3);

        let msgs = MessageRepo::list_for_chat(
            &pool,
            "dev1",
            "628111@s.whatsapp.net",
            &ChatMessagesFilter::default(),
        )
        .await
        .unwrap();
        assert_eq!(msgs.data.len(), 1);
        assert_eq!(msgs.data[0].content, "From history");
        assert_eq!(msgs.data[0].reactions.len(), 1);
        assert_eq!(msgs.data[0].reactions[0].emoji, "🔥");

        let persisted_contacts = ContactRepo::list_for_device(&pool, "dev1").await.unwrap();
        assert_eq!(persisted_contacts.len(), 2);

        // 2. OnDemand HistorySync persists and emits BackendEvent::Message
        let mut hs_od = wa::HistorySync::default();
        hs_od.sync_type = wa::history_sync::HistorySyncType::ON_DEMAND;
        let mut conv2 = wa::Conversation::default();
        conv2.id = "628111@s.whatsapp.net".to_string();
        let mut wmi2 = wa::WebMessageInfo::default();
        wmi2.key = MessageField::some({
            let mut k = wa::MessageKey::default();
            k.remote_jid = Some("628111@s.whatsapp.net".to_string());
            k.from_me = Some(false);
            k.id = Some("HIST-OD-1".to_string());
            k
        });
        wmi2.message_timestamp = Some(1765000010);
        wmi2.message = MessageField::some(wa::Message::text("On demand msg"));
        conv2.messages.push({
            let mut hm = wa::HistorySyncMsg::default();
            hm.message = MessageField::some(wmi2);
            hm
        });
        hs_od.conversations.push(conv2);

        handle_history_sync(
            "dev1",
            "628000@s.whatsapp.net",
            &hs_od,
            &tx,
            &contacts,
            Some(&pool),
        )
        .await;

        let ev = rx.try_recv().expect("OnDemand emits BackendEvent::Message");
        assert!(matches!(ev, BackendEvent::Message(p) if p.id == "HIST-OD-1"));

        // 3. Inbound PinInChatMessage updates DB and emits no BackendEvent::Message
        let info = test_message_info("PIN-OP", "628111@s.whatsapp.net", "628111@s.whatsapp.net", false);
        let mut pin_msg = wa::Message::default();
        pin_msg.pin_in_chat_message = MessageField::some({
            let mut p = wa::message::PinInChatMessage::default();
            p.r#type = Some(wa::message::pin_in_chat_message::Type::PinForAll);
            p.key = MessageField::some({
                let mut k = wa::MessageKey::default();
                k.remote_jid = Some("628111@s.whatsapp.net".to_string());
                k.id = Some("HIST-1".to_string());
                k
            });
            p
        });
        handle_inbound_message(
            "dev1",
            "628000@s.whatsapp.net",
            &info,
            &pin_msg,
            &tx,
            &contacts,
            Some(&pool),
        )
        .await;
        assert!(rx.try_recv().is_err());
        let pinned_rec =
            MessageRepo::get(&pool, "dev1", "HIST-1", Some("628111@s.whatsapp.net"))
                .await
                .unwrap();
        assert!(pinned_rec.is_pinned);

        // 4. Inbound EphemeralSetting updates DB and emits no BackendEvent::Message
        let mut eph_msg = wa::Message::default();
        eph_msg.protocol_message = MessageField::some({
            let mut pm = wa::message::ProtocolMessage::default();
            pm.r#type = Some(wa::message::protocol_message::Type::EphemeralSetting);
            pm.ephemeral_expiration = Some(604800);
            pm
        });
        handle_inbound_message(
            "dev1",
            "628000@s.whatsapp.net",
            &info,
            &eph_msg,
            &tx,
            &contacts,
            Some(&pool),
        )
        .await;
        assert!(rx.try_recv().is_err());
        let updated_chat = ChatRepo::get_optional(&pool, "dev1", "628111@s.whatsapp.net")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(updated_chat.ephemeral_expiration, 604800);
    }
}
