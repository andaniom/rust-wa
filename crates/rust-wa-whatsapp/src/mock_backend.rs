use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use rust_wa_core::db::pool::now_rfc3339;
use rust_wa_core::domain::{
    AvatarResult, BackendEvent, BusinessProfileResult, ChatPresenceAction, ContactEntry,
    DeviceStatusSnapshot, DownloadedMedia, GroupInfoResult, GroupParticipant, JoinRequestEntry,
    MediaDownloadRef, MessageTargetContext, NewsletterInfoResult, NewsletterMessageResult,
    ParticipantAction, ParticipantActionOutcome, PhoneCheckResult, PrivacySettingsResult,
    QrLoginResponse, SendContactCmd, SendInteractiveCmd, SendLinkCmd, SendLocationCmd,
    SendMediaCmd, SendMessageOutcome, SendPollCmd, SendTextCmd, UploadedMediaMetadata,
    UserInfoResult, normalize_jid, strip_ad_suffix,
};
use rust_wa_core::error::AppError;
use rust_wa_core::traits::{DeviceClient, WhatsAppBackend};
use sha2::{Digest, Sha256};
use tokio::sync::{RwLock, broadcast};
use uuid::Uuid;

use crate::jid::extract_group_invite_code;
use crate::qr::{DEFAULT_QR_DURATION_SECS, build_qr_login_response};

#[derive(Debug, Clone)]
pub struct MockSentMessage {
    pub device_id: String,
    pub message_id: String,
    pub chat_jid: String,
    pub kind: String,
    pub content: String,
    pub media_type: Option<String>,
    pub mime_type: Option<String>,
    pub filename: Option<String>,
    pub media_bytes: Option<Bytes>,
    pub timestamp: String,
}

#[derive(Debug, Clone)]
struct MockGroupState {
    info: GroupInfoResult,
    invite_code: String,
    photo_id: Option<String>,
}

#[derive(Debug, Clone)]
struct MockNewsletterState {
    info: NewsletterInfoResult,
    followed: bool,
    messages: Vec<NewsletterMessageResult>,
}

#[derive(Debug, Default)]
struct MockDeviceState {
    is_connected: bool,
    is_logged_in: bool,
    jid: String,
    ad_jid: String,
    push_name: String,
    latest_qr: Option<String>,
    latest_pair_code: Option<String>,
    presence_available: bool,
    fail_next_send: Option<String>,

    sent_messages: Vec<MockSentMessage>,
    stored_media: HashMap<(String, String), DownloadedMedia>,
    reactions: HashMap<(String, String), String>,
    revoked_messages: HashSet<(String, String)>,
    deleted_messages: HashSet<(String, String)>,
    edited_messages: HashMap<(String, String), String>,
    read_messages: HashSet<(String, String)>,
    played_messages: HashSet<(String, String)>,
    starred_messages: HashSet<(String, String)>,
    pinned_messages: HashMap<(String, String), Option<u32>>,
    action_contexts: Vec<(String, String, String, bool, Option<String>)>,

    avatars: HashMap<String, AvatarResult>,
    avatar_queries: Vec<(String, bool, bool)>,
    hidden_avatars: HashSet<String>,
    contacts: Vec<ContactEntry>,
    blocklist: HashSet<String>,
    business_profiles: HashMap<String, BusinessProfileResult>,
    presence_subscriptions: HashSet<String>,
    privacy: Option<PrivacySettingsResult>,

    pinned_chats: HashSet<String>,
    archived_chats: HashSet<String>,
    chat_read_state: HashMap<String, bool>,
    disappearing_chats: HashMap<String, u32>,
    history_requests: Vec<(String, String, bool, u32)>,

    groups: HashMap<String, MockGroupState>,
    invite_index: HashMap<String, String>,
    join_requests: HashMap<String, Vec<JoinRequestEntry>>,

    newsletters: HashMap<String, MockNewsletterState>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct PersistedMockSession {
    jid: String,
    ad_jid: String,
    push_name: String,
}

pub struct MockDeviceClient {
    device_id: String,
    session_db_path: PathBuf,
    event_tx: broadcast::Sender<BackendEvent>,
    state: Arc<RwLock<MockDeviceState>>,
    seq: AtomicU64,
}

impl MockDeviceClient {
    fn new(
        device_id: String,
        session_db_path: PathBuf,
        event_tx: broadcast::Sender<BackendEvent>,
        persisted: Option<PersistedMockSession>,
    ) -> Self {
        let (is_logged_in, jid, ad_jid, push_name) = match persisted {
            Some(s) if !s.jid.is_empty() => (true, s.jid, s.ad_jid, s.push_name),
            _ => (false, String::new(), String::new(), String::new()),
        };
        let state = MockDeviceState {
            is_connected: false,
            is_logged_in,
            jid,
            ad_jid,
            push_name,
            privacy: Some(PrivacySettingsResult {
                group_add: "contacts".to_string(),
                last_seen: "all".to_string(),
                status: "contacts".to_string(),
                profile: "all".to_string(),
                read_receipts: "all".to_string(),
            }),
            ..MockDeviceState::default()
        };
        Self {
            device_id,
            session_db_path,
            event_tx,
            state: Arc::new(RwLock::new(state)),
            seq: AtomicU64::new(1),
        }
    }

    fn next_msg_id(&self) -> String {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let suffix = Uuid::new_v4().simple().to_string();
        format!("MOCK{n:04}{}", suffix[..8].to_ascii_uppercase())
    }

    async fn require_logged_in(&self) -> Result<(String, Option<String>), AppError> {
        let mut guard = self.state.write().await;
        if !guard.is_logged_in || guard.jid.is_empty() {
            return Err(AppError::DeviceNotLoggedIn(self.device_id.clone()));
        }
        let fail = guard.fail_next_send.take();
        Ok((guard.jid.clone(), fail))
    }

    pub async fn sent_messages(&self) -> Vec<MockSentMessage> {
        self.state.read().await.sent_messages.clone()
    }

    pub async fn set_fail_next_send(&self, error: Option<String>) {
        self.state.write().await.fail_next_send = error;
    }

    pub async fn seed_contact(&self, entry: ContactEntry) {
        self.state.write().await.contacts.push(entry);
    }

    pub async fn seed_avatar(&self, jid: &str, avatar: Option<AvatarResult>, hidden: bool) {
        let normalized = normalize_jid(jid).unwrap_or_else(|_| jid.to_string());
        let mut st = self.state.write().await;
        if hidden {
            st.hidden_avatars.insert(normalized);
        } else if let Some(av) = avatar {
            st.avatars.insert(normalized, av);
        }
    }

    pub async fn seed_business_profile(&self, profile: BusinessProfileResult) {
        self.state
            .write()
            .await
            .business_profiles
            .insert(profile.jid.clone(), profile);
    }

    pub async fn seed_join_request(&self, group_jid: &str, req: JoinRequestEntry) {
        let gjid = normalize_jid(group_jid).unwrap_or_else(|_| group_jid.to_string());
        self.state
            .write()
            .await
            .join_requests
            .entry(gjid)
            .or_default()
            .push(req);
    }

    pub async fn seed_newsletter(
        &self,
        info: NewsletterInfoResult,
        followed: bool,
        messages: Vec<NewsletterMessageResult>,
    ) {
        self.state.write().await.newsletters.insert(
            info.jid.clone(),
            MockNewsletterState {
                info,
                followed,
                messages,
            },
        );
    }

    pub async fn seed_media(&self, chat_jid: &str, message_id: &str, media: DownloadedMedia) {
        self.state
            .write()
            .await
            .stored_media
            .insert((chat_jid.to_string(), message_id.to_string()), media);
    }

    pub async fn simulate_qr_scan(&self, raw_jid: &str, push_name: &str) -> Result<(), AppError> {
        self.complete_pairing(raw_jid, push_name).await
    }

    pub async fn simulate_pair_code_complete(
        &self,
        raw_jid: &str,
        push_name: &str,
    ) -> Result<(), AppError> {
        self.complete_pairing(raw_jid, push_name).await
    }

    async fn complete_pairing(&self, raw_jid: &str, push_name: &str) -> Result<(), AppError> {
        let normalized = normalize_jid(raw_jid)?;
        let bare = strip_ad_suffix(&normalized);
        let ad_jid = if let Some((u, d)) = bare.split_once('@') {
            format!("{u}:1@{d}")
        } else {
            bare.clone()
        };
        let now = now_rfc3339();
        {
            let mut st = self.state.write().await;
            st.is_connected = true;
            st.is_logged_in = true;
            st.jid = bare.clone();
            st.ad_jid = ad_jid.clone();
            st.push_name = push_name.to_string();
            st.latest_qr = None;
            st.latest_pair_code = None;
        }
        let persisted = PersistedMockSession {
            jid: bare.clone(),
            ad_jid: ad_jid.clone(),
            push_name: push_name.to_string(),
        };
        if let Ok(bytes) = serde_json::to_vec(&persisted) {
            let _ = tokio::fs::write(&self.session_db_path, bytes).await;
        }
        let _ = self.event_tx.send(BackendEvent::DevicePaired {
            device_id: self.device_id.clone(),
            device_jid: bare.clone(),
            ad_jid,
            push_name: push_name.to_string(),
            timestamp: now.clone(),
        });
        let _ = self.event_tx.send(BackendEvent::DeviceConnected {
            device_id: self.device_id.clone(),
            device_jid: bare,
            timestamp: now,
        });
        Ok(())
    }

    pub async fn simulate_disconnect(&self, reason: &str) -> Result<(), AppError> {
        let jid = {
            let mut st = self.state.write().await;
            st.is_connected = false;
            st.jid.clone()
        };
        let _ = self.event_tx.send(BackendEvent::DeviceDisconnected {
            device_id: self.device_id.clone(),
            device_jid: jid,
            reason: reason.to_string(),
            timestamp: now_rfc3339(),
        });
        Ok(())
    }

    pub fn inject_event(&self, event: BackendEvent) {
        let _ = self.event_tx.send(event);
    }

    /// Inspect pinned/archived/disappearing chat state for tests.
    pub async fn chat_flags(&self, chat_jid: &str) -> (bool, bool, u32) {
        let st = self.state.read().await;
        (
            st.pinned_chats.contains(chat_jid),
            st.archived_chats.contains(chat_jid),
            st.disappearing_chats.get(chat_jid).copied().unwrap_or(0),
        )
    }

    pub async fn chat_read_state(&self, chat_jid: &str) -> Option<bool> {
        self.state.read().await.chat_read_state.get(chat_jid).copied()
    }

    pub async fn action_contexts(&self) -> Vec<(String, String, String, bool, Option<String>)> {
        self.state.read().await.action_contexts.clone()
    }

    pub async fn avatar_queries(&self) -> Vec<(String, bool, bool)> {
        self.state.read().await.avatar_queries.clone()
    }
}

#[async_trait]
impl DeviceClient for MockDeviceClient {
    fn device_id(&self) -> &str {
        &self.device_id
    }

    async fn status(&self) -> DeviceStatusSnapshot {
        let st = self.state.read().await;
        DeviceStatusSnapshot {
            device_id: self.device_id.clone(),
            is_connected: st.is_connected,
            is_logged_in: st.is_logged_in,
            jid: st.jid.clone(),
            ad_jid: st.ad_jid.clone(),
            push_name: st.push_name.clone(),
        }
    }

    async fn login_qr(&self) -> Result<QrLoginResponse, AppError> {
        let qr_payload = {
            let mut st = self.state.write().await;
            if st.is_logged_in {
                return Err(AppError::InvalidRequest(format!(
                    "device '{}' is already logged in",
                    self.device_id
                )));
            }
            let qr = format!(
                "2@mock-qr-{}-{},{}",
                self.device_id,
                Uuid::new_v4().simple(),
                self.seq.fetch_add(1, Ordering::Relaxed)
            );
            st.latest_qr = Some(qr.clone());
            qr
        };

        let resp =
            build_qr_login_response(&self.device_id, qr_payload.clone(), DEFAULT_QR_DURATION_SECS)?;
        let _ = self.event_tx.send(BackendEvent::DeviceQr {
            device_id: self.device_id.clone(),
            device_jid: String::new(),
            timestamp: now_rfc3339(),
            qr_code: resp.qr_code.clone(),
            qr_image_base64: resp.qr_image_base64.clone(),
            expires_in_secs: resp.qr_duration,
        });
        Ok(resp)
    }

    async fn login_with_code(&self, phone: &str) -> Result<String, AppError> {
        let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.len() < 7 {
            return Err(AppError::InvalidRequest(
                "phone number must contain at least 7 digits".to_string(),
            ));
        }

        let code = {
            let mut st = self.state.write().await;
            if st.is_logged_in {
                return Err(AppError::InvalidRequest(format!(
                    "device '{}' is already logged in",
                    self.device_id
                )));
            }
            let n = self.seq.fetch_add(1, Ordering::Relaxed);
            let c = format!("PAIR{n:04}");
            st.latest_pair_code = Some(c.clone());
            c
        };

        let _ = self.event_tx.send(BackendEvent::DevicePairCode {
            device_id: self.device_id.clone(),
            device_jid: String::new(),
            timestamp: now_rfc3339(),
            pair_code: code.clone(),
        });
        Ok(code)
    }

    async fn logout(&self) -> Result<(), AppError> {
        let prev_jid = {
            let mut st = self.state.write().await;
            let prev = st.jid.clone();
            st.is_connected = false;
            st.is_logged_in = false;
            st.jid.clear();
            st.ad_jid.clear();
            st.push_name.clear();
            st.latest_qr = None;
            st.latest_pair_code = None;
            prev
        };
        let _ = self.event_tx.send(BackendEvent::DeviceLoggedOut {
            device_id: self.device_id.clone(),
            device_jid: prev_jid,
            reason: "client logout".to_string(),
            timestamp: now_rfc3339(),
        });
        Ok(())
    }

    async fn reconnect(&self) -> Result<(), AppError> {
        let jid = {
            let mut st = self.state.write().await;
            if st.jid.is_empty() {
                return Err(AppError::DeviceNotLoggedIn(self.device_id.clone()));
            }
            st.is_connected = true;
            st.is_logged_in = true;
            st.jid.clone()
        };
        let _ = self.event_tx.send(BackendEvent::DeviceConnected {
            device_id: self.device_id.clone(),
            device_jid: jid,
            timestamp: now_rfc3339(),
        });
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), AppError> {
        let mut st = self.state.write().await;
        st.is_connected = false;
        Ok(())
    }

    async fn send_text(&self, req: SendTextCmd) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        self.state.write().await.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: "text".to_string(),
            content: req.message,
            media_type: None,
            mime_type: None,
            filename: None,
            media_bytes: None,
            timestamp: now.clone(),
        });
        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: None,
        })
    }

    async fn send_media(&self, req: SendMediaCmd) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        let media_type = req.kind.as_str().to_string();
        let filename = req.filename.clone().unwrap_or_default();

        let uploaded = if let Some(reused) = req.reused_upload {
            reused
        } else {
            let file_sha256 = Sha256::digest(&req.data).to_vec();
            let mut enc_hasher = Sha256::new();
            enc_hasher.update(b"mock-enc:");
            enc_hasher.update(&req.data);
            let file_enc_sha256 = enc_hasher.finalize().to_vec();
            UploadedMediaMetadata {
                url: format!("https://mmg.whatsapp.net/mock/{chat_jid}/{msg_id}"),
                direct_path: format!("/v/mock/{chat_jid}/{msg_id}"),
                media_key: vec![1u8; 32],
                file_sha256,
                file_enc_sha256,
                file_length: req.data.len() as i64,
            }
        };

        let mut st = self.state.write().await;
        if !req.data.is_empty() {
            st.stored_media.insert(
                (chat_jid.clone(), msg_id.clone()),
                DownloadedMedia {
                    data: req.data.clone(),
                    mime_type: req.mime_type.clone(),
                    filename: filename.clone(),
                    media_type: media_type.clone(),
                },
            );
        }
        st.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: media_type.clone(),
            content: req.caption.unwrap_or_default(),
            media_type: Some(media_type),
            mime_type: Some(req.mime_type),
            filename: Some(filename),
            media_bytes: (!req.data.is_empty()).then_some(req.data),
            timestamp: now.clone(),
        });

        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: Some(uploaded),
        })
    }

    async fn send_contact(&self, req: SendContactCmd) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        self.state.write().await.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: "contact".to_string(),
            content: format!("{}: {}", req.contact_name, req.contact_phone),
            media_type: Some("contact".to_string()),
            mime_type: None,
            filename: None,
            media_bytes: None,
            timestamp: now.clone(),
        });
        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: None,
        })
    }

    async fn send_link(&self, req: SendLinkCmd) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        let content = match req.caption {
            Some(c) if !c.is_empty() => format!("{c}\n{}", req.link),
            _ => req.link,
        };
        self.state.write().await.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: "link".to_string(),
            content,
            media_type: None,
            mime_type: None,
            filename: None,
            media_bytes: None,
            timestamp: now.clone(),
        });
        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: None,
        })
    }

    async fn send_location(&self, req: SendLocationCmd) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        self.state.write().await.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: "location".to_string(),
            content: format!(
                "{:.6},{:.6} {}",
                req.latitude,
                req.longitude,
                req.name.unwrap_or_default()
            ),
            media_type: Some("location".to_string()),
            mime_type: None,
            filename: None,
            media_bytes: None,
            timestamp: now.clone(),
        });
        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: None,
        })
    }

    async fn send_poll(&self, req: SendPollCmd) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        if req.options.len() < 2 {
            return Err(AppError::InvalidRequest(
                "poll must contain at least 2 options".to_string(),
            ));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        self.state.write().await.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: "poll".to_string(),
            content: req.question,
            media_type: Some("poll".to_string()),
            mime_type: None,
            filename: None,
            media_bytes: None,
            timestamp: now.clone(),
        });
        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: None,
        })
    }

    async fn send_interactive(
        &self,
        req: SendInteractiveCmd,
    ) -> Result<SendMessageOutcome, AppError> {
        let (_own, fail) = self.require_logged_in().await?;
        if let Some(err) = fail {
            return Err(AppError::Internal(err));
        }
        let chat_jid = normalize_jid(&req.phone)?;
        let msg_id = req.message_id.unwrap_or_else(|| self.next_msg_id());
        let now = now_rfc3339();
        self.state.write().await.sent_messages.push(MockSentMessage {
            device_id: self.device_id.clone(),
            message_id: msg_id.clone(),
            chat_jid: chat_jid.clone(),
            kind: "interactive".to_string(),
            content: req.body,
            media_type: None,
            mime_type: None,
            filename: None,
            media_bytes: None,
            timestamp: now.clone(),
        });
        Ok(SendMessageOutcome {
            message_id: msg_id,
            status: "sent".to_string(),
            chat_jid,
            timestamp: now,
            media: None,
        })
    }

    async fn send_presence(&self, available: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        self.state.write().await.presence_available = available;
        Ok(())
    }

    async fn send_chat_presence(
        &self,
        chat_jid: &str,
        _action: ChatPresenceAction,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let _ = normalize_jid(chat_jid)?;
        Ok(())
    }

    async fn revoke_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        ctx: MessageTargetContext,
    ) -> Result<SendMessageOutcome, AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let now = now_rfc3339();
        let mut st = self.state.write().await;
        st.revoked_messages
            .insert((chat.clone(), message_id.to_string()));
        st.action_contexts.push((
            "revoke".to_string(),
            chat.clone(),
            message_id.to_string(),
            ctx.from_me,
            ctx.participant,
        ));
        Ok(SendMessageOutcome {
            message_id: self.next_msg_id(),
            status: "revoked".to_string(),
            chat_jid: chat,
            timestamp: now,
            media: None,
        })
    }

    async fn delete_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        st.deleted_messages
            .insert((chat.clone(), message_id.to_string()));
        st.action_contexts.push((
            "delete".to_string(),
            chat,
            message_id.to_string(),
            ctx.from_me,
            ctx.participant,
        ));
        Ok(())
    }

    async fn react_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        emoji: &str,
        ctx: MessageTargetContext,
    ) -> Result<SendMessageOutcome, AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let now = now_rfc3339();
        let mut st = self.state.write().await;
        st.reactions
            .insert((chat.clone(), message_id.to_string()), emoji.to_string());
        st.action_contexts.push((
            "react".to_string(),
            chat.clone(),
            message_id.to_string(),
            ctx.from_me,
            ctx.participant,
        ));
        Ok(SendMessageOutcome {
            message_id: self.next_msg_id(),
            status: "reacted".to_string(),
            chat_jid: chat,
            timestamp: now,
            media: None,
        })
    }

    async fn update_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        new_text: &str,
    ) -> Result<SendMessageOutcome, AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let now = now_rfc3339();
        self.state.write().await.edited_messages.insert(
            (chat.clone(), message_id.to_string()),
            new_text.to_string(),
        );
        Ok(SendMessageOutcome {
            message_id: self.next_msg_id(),
            status: "edited".to_string(),
            chat_jid: chat,
            timestamp: now,
            media: None,
        })
    }

    async fn mark_read(
        &self,
        chat_jid: &str,
        message_ids: Vec<String>,
        participant: Option<&str>,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        for id in message_ids {
            st.read_messages.insert((chat.clone(), id.clone()));
            st.action_contexts.push((
                "mark_read".to_string(),
                chat.clone(),
                id,
                false,
                participant.map(ToString::to_string),
            ));
        }
        Ok(())
    }

    async fn mark_played(
        &self,
        chat_jid: &str,
        message_id: &str,
        participant: Option<&str>,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        st.played_messages
            .insert((chat.clone(), message_id.to_string()));
        st.action_contexts.push((
            "mark_played".to_string(),
            chat,
            message_id.to_string(),
            false,
            participant.map(ToString::to_string),
        ));
        Ok(())
    }

    async fn star_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        starred: bool,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        if starred {
            st.starred_messages
                .insert((chat.clone(), message_id.to_string()));
        } else {
            st.starred_messages
                .remove(&(chat.clone(), message_id.to_string()));
        }
        st.action_contexts.push((
            "star".to_string(),
            chat,
            message_id.to_string(),
            ctx.from_me,
            ctx.participant,
        ));
        Ok(())
    }

    async fn pin_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        pinned: bool,
        duration_secs: Option<u32>,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        if pinned {
            st.pinned_messages
                .insert((chat.clone(), message_id.to_string()), duration_secs);
        } else {
            st.pinned_messages
                .remove(&(chat.clone(), message_id.to_string()));
        }
        st.action_contexts.push((
            "pin".to_string(),
            chat,
            message_id.to_string(),
            ctx.from_me,
            ctx.participant,
        ));
        Ok(())
    }

    async fn download_media(
        &self,
        media_ref: MediaDownloadRef,
    ) -> Result<DownloadedMedia, AppError> {
        let _ = self.require_logged_in().await?;
        let st = self.state.read().await;
        if let Some(found) = st
            .stored_media
            .get(&(media_ref.chat_jid.clone(), media_ref.message_id.clone()))
        {
            return Ok(found.clone());
        }
        Err(AppError::NotFound(format!(
            "mock media for message '{}' not found",
            media_ref.message_id
        )))
    }

    async fn user_info(&self, phone_or_jid: &str) -> Result<UserInfoResult, AppError> {
        let _ = self.require_logged_in().await?;
        let jid = normalize_jid(phone_or_jid)?;
        Ok(UserInfoResult {
            jid: jid.clone(),
            verified_name: None,
            status: Some("Hey there! I am using WhatsApp.".to_string()),
            picture_id: None,
            devices: vec![jid],
        })
    }

    async fn user_avatar(
        &self,
        phone_or_jid: &str,
        is_preview: bool,
        is_community: bool,
    ) -> Result<AvatarResult, AppError> {
        let _ = self.require_logged_in().await?;
        let jid = normalize_jid(phone_or_jid)?;
        let mut st = self.state.write().await;
        st.avatar_queries
            .push((jid.clone(), is_preview, is_community));
        if st.hidden_avatars.contains(&jid) {
            return Err(AppError::AvatarHidden);
        }
        if let Some(av) = st.avatars.get(&jid) {
            let mut out = av.clone();
            out.avatar_type = if is_preview { "preview" } else { "full" }.to_string();
            return Ok(out);
        }
        Err(AppError::AvatarNotSet)
    }

    async fn set_avatar(&self, image_bytes: Bytes) -> Result<(), AppError> {
        let (own, _) = self.require_logged_in().await?;
        if image_bytes.is_empty() {
            return Err(AppError::InvalidRequest(
                "avatar image bytes must not be empty".to_string(),
            ));
        }
        self.state.write().await.avatars.insert(
            own,
            AvatarResult {
                url: "https://pps.whatsapp.net/mock-avatar.jpg".to_string(),
                id: Uuid::new_v4().simple().to_string(),
                avatar_type: "full".to_string(),
            },
        );
        Ok(())
    }

    async fn set_push_name(&self, name: &str) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        if name.trim().is_empty() {
            return Err(AppError::InvalidRequest(
                "push_name must not be empty".to_string(),
            ));
        }
        self.state.write().await.push_name = name.to_string();
        Ok(())
    }

    async fn privacy_settings(&self) -> Result<PrivacySettingsResult, AppError> {
        let _ = self.require_logged_in().await?;
        Ok(self
            .state
            .read()
            .await
            .privacy
            .clone()
            .unwrap_or(PrivacySettingsResult {
                group_add: "contacts".to_string(),
                last_seen: "all".to_string(),
                status: "contacts".to_string(),
                profile: "all".to_string(),
                read_receipts: "all".to_string(),
            }))
    }

    async fn check_phones(&self, phones: Vec<String>) -> Result<Vec<PhoneCheckResult>, AppError> {
        let _ = self.require_logged_in().await?;
        let mut results = Vec::with_capacity(phones.len());
        for phone in phones {
            let normalized = normalize_jid(&phone).ok();
            results.push(PhoneCheckResult {
                query: phone,
                is_on_whatsapp: normalized.is_some(),
                jid: normalized,
            });
        }
        Ok(results)
    }

    async fn business_profile(
        &self,
        phone_or_jid: &str,
    ) -> Result<BusinessProfileResult, AppError> {
        let _ = self.require_logged_in().await?;
        let jid = normalize_jid(phone_or_jid)?;
        let st = self.state.read().await;
        Ok(st
            .business_profiles
            .get(&jid)
            .cloned()
            .unwrap_or(BusinessProfileResult {
                jid,
                address: None,
                description: None,
                email: None,
                website: None,
                category: None,
            }))
    }

    async fn list_contacts(&self) -> Result<Vec<ContactEntry>, AppError> {
        let _ = self.require_logged_in().await?;
        Ok(self.state.read().await.contacts.clone())
    }

    async fn list_blocklist(&self) -> Result<Vec<String>, AppError> {
        let _ = self.require_logged_in().await?;
        let mut list: Vec<String> = self.state.read().await.blocklist.iter().cloned().collect();
        list.sort();
        Ok(list)
    }

    async fn set_block(&self, jid: &str, blocked: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let normalized = normalize_jid(jid)?;
        let mut st = self.state.write().await;
        if blocked {
            st.blocklist.insert(normalized);
        } else {
            st.blocklist.remove(&normalized);
        }
        Ok(())
    }

    async fn subscribe_presence(&self, jid: &str) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let normalized = normalize_jid(jid)?;
        self.state
            .write()
            .await
            .presence_subscriptions
            .insert(normalized);
        Ok(())
    }

    async fn set_chat_read(&self, chat_jid: &str, read: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        self.state.write().await.chat_read_state.insert(chat, read);
        Ok(())
    }

    async fn set_chat_pin(&self, chat_jid: &str, pinned: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        if pinned {
            st.pinned_chats.insert(chat);
        } else {
            st.pinned_chats.remove(&chat);
        }
        Ok(())
    }

    async fn set_chat_archive(&self, chat_jid: &str, archived: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        let mut st = self.state.write().await;
        if archived {
            st.archived_chats.insert(chat);
        } else {
            st.archived_chats.remove(&chat);
        }
        Ok(())
    }

    async fn set_chat_disappearing(
        &self,
        chat_jid: &str,
        duration_secs: u32,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        self.state
            .write()
            .await
            .disappearing_chats
            .insert(chat, duration_secs);
        Ok(())
    }

    async fn request_chat_history(
        &self,
        chat_jid: &str,
        oldest_msg_id: &str,
        oldest_from_me: bool,
        count: u32,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let chat = normalize_jid(chat_jid)?;
        self.state.write().await.history_requests.push((
            chat,
            oldest_msg_id.to_string(),
            oldest_from_me,
            count,
        ));
        Ok(())
    }

    async fn list_joined_groups(
        &self,
        with_participants: bool,
    ) -> Result<Vec<GroupInfoResult>, AppError> {
        let _ = self.require_logged_in().await?;
        let st = self.state.read().await;
        Ok(st
            .groups
            .values()
            .map(|g| {
                let mut info = g.info.clone();
                if !with_participants {
                    info.participants.clear();
                }
                info
            })
            .collect())
    }

    async fn group_info(&self, group_jid: &str) -> Result<GroupInfoResult, AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        self.state
            .read()
            .await
            .groups
            .get(&gjid)
            .map(|g| g.info.clone())
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))
    }

    async fn create_group(
        &self,
        title: &str,
        participants: Vec<String>,
    ) -> Result<GroupInfoResult, AppError> {
        let (own_jid, _) = self.require_logged_in().await?;
        if title.trim().is_empty() {
            return Err(AppError::InvalidRequest(
                "group title must not be empty".to_string(),
            ));
        }

        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let group_jid = format!("120363{:012}@g.us", 100_000 + n);
        let invite_code = format!("MOCKINV{n:04}");

        let mut members = vec![GroupParticipant {
            jid: own_jid.clone(),
            is_admin: true,
            is_super_admin: true,
            display_name: None,
        }];
        for p in participants {
            let p_jid = normalize_jid(&p)?;
            if p_jid != own_jid && !members.iter().any(|m| m.jid == p_jid) {
                members.push(GroupParticipant {
                    jid: p_jid,
                    is_admin: false,
                    is_super_admin: false,
                    display_name: None,
                });
            }
        }

        let info = GroupInfoResult {
            jid: group_jid.clone(),
            name: title.to_string(),
            topic: None,
            owner_jid: Some(own_jid),
            is_locked: false,
            is_announce: false,
            is_ephemeral: false,
            ephemeral_expiration: 0,
            participant_count: members.len(),
            participants: members,
        };

        let mut st = self.state.write().await;
        st.invite_index
            .insert(invite_code.clone(), group_jid.clone());
        st.groups.insert(
            group_jid,
            MockGroupState {
                info: info.clone(),
                invite_code,
                photo_id: None,
            },
        );
        Ok(info)
    }

    async fn update_group_participants(
        &self,
        group_jid: &str,
        participants: Vec<String>,
        action: ParticipantAction,
    ) -> Result<Vec<ParticipantActionOutcome>, AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let group = st
            .groups
            .get_mut(&gjid)
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;

        let mut outcomes = Vec::with_capacity(participants.len());
        for raw in participants {
            let p_jid = normalize_jid(&raw)?;
            match action {
                ParticipantAction::Add => {
                    if !group.info.participants.iter().any(|p| p.jid == p_jid) {
                        group.info.participants.push(GroupParticipant {
                            jid: p_jid.clone(),
                            is_admin: false,
                            is_super_admin: false,
                            display_name: None,
                        });
                    }
                    outcomes.push(ParticipantActionOutcome {
                        jid: p_jid,
                        status: "200".to_string(),
                        error: None,
                    });
                }
                ParticipantAction::Remove => {
                    let prev_len = group.info.participants.len();
                    group.info.participants.retain(|p| p.jid != p_jid);
                    let removed = group.info.participants.len() < prev_len;
                    outcomes.push(ParticipantActionOutcome {
                        jid: p_jid,
                        status: if removed { "200" } else { "404" }.to_string(),
                        error: if removed {
                            None
                        } else {
                            Some("participant not in group".to_string())
                        },
                    });
                }
                ParticipantAction::Promote => {
                    if let Some(p) = group.info.participants.iter_mut().find(|p| p.jid == p_jid) {
                        p.is_admin = true;
                        outcomes.push(ParticipantActionOutcome {
                            jid: p_jid,
                            status: "200".to_string(),
                            error: None,
                        });
                    } else {
                        outcomes.push(ParticipantActionOutcome {
                            jid: p_jid,
                            status: "404".to_string(),
                            error: Some("participant not in group".to_string()),
                        });
                    }
                }
                ParticipantAction::Demote => {
                    if let Some(p) = group.info.participants.iter_mut().find(|p| p.jid == p_jid) {
                        p.is_admin = false;
                        p.is_super_admin = false;
                        outcomes.push(ParticipantActionOutcome {
                            jid: p_jid,
                            status: "200".to_string(),
                            error: None,
                        });
                    } else {
                        outcomes.push(ParticipantActionOutcome {
                            jid: p_jid,
                            status: "404".to_string(),
                            error: Some("participant not in group".to_string()),
                        });
                    }
                }
            }
        }
        group.info.participant_count = group.info.participants.len();
        Ok(outcomes)
    }

    async fn join_group_with_link(&self, link_or_code: &str) -> Result<String, AppError> {
        let (own_jid, _) = self.require_logged_in().await?;
        let code = extract_group_invite_code(link_or_code)?;
        let mut st = self.state.write().await;
        let gjid = st
            .invite_index
            .get(&code)
            .cloned()
            .ok_or_else(|| AppError::NotFound(format!("invite code '{code}' not found")))?;
        if let Some(g) = st.groups.get_mut(&gjid)
            && !g.info.participants.iter().any(|p| p.jid == own_jid)
        {
            g.info.participants.push(GroupParticipant {
                jid: own_jid,
                is_admin: false,
                is_super_admin: false,
                display_name: None,
            });
            g.info.participant_count = g.info.participants.len();
        }
        Ok(gjid)
    }

    async fn group_info_from_link(&self, link_or_code: &str) -> Result<GroupInfoResult, AppError> {
        let _ = self.require_logged_in().await?;
        let code = extract_group_invite_code(link_or_code)?;
        let st = self.state.read().await;
        let gjid = st
            .invite_index
            .get(&code)
            .ok_or_else(|| AppError::NotFound(format!("invite code '{code}' not found")))?;
        st.groups
            .get(gjid)
            .map(|g| g.info.clone())
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))
    }

    async fn group_participant_requests(
        &self,
        group_jid: &str,
    ) -> Result<Vec<JoinRequestEntry>, AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let st = self.state.read().await;
        if !st.groups.contains_key(&gjid) {
            return Err(AppError::NotFound(format!("group '{gjid}' not found")));
        }
        Ok(st.join_requests.get(&gjid).cloned().unwrap_or_default())
    }

    async fn resolve_group_requests(
        &self,
        group_jid: &str,
        participants: Vec<String>,
        approve: bool,
    ) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut normalized = HashSet::new();
        for p in participants {
            normalized.insert(normalize_jid(&p)?);
        }

        let mut st = self.state.write().await;
        if !st.groups.contains_key(&gjid) {
            return Err(AppError::NotFound(format!("group '{gjid}' not found")));
        }
        if let Some(reqs) = st.join_requests.get_mut(&gjid) {
            reqs.retain(|r| !normalized.contains(&r.jid));
        }
        if approve && let Some(group) = st.groups.get_mut(&gjid) {
            for p_jid in normalized {
                if !group.info.participants.iter().any(|p| p.jid == p_jid) {
                    group.info.participants.push(GroupParticipant {
                        jid: p_jid,
                        is_admin: false,
                        is_super_admin: false,
                        display_name: None,
                    });
                }
            }
            group.info.participant_count = group.info.participants.len();
        }
        Ok(())
    }

    async fn leave_group(&self, group_jid: &str) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        if st.groups.remove(&gjid).is_none() {
            return Err(AppError::NotFound(format!("group '{gjid}' not found")));
        }
        st.invite_index.retain(|_, v| v != &gjid);
        Ok(())
    }

    async fn set_group_photo(
        &self,
        group_jid: &str,
        image_bytes: Option<Bytes>,
    ) -> Result<Option<String>, AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let group = st
            .groups
            .get_mut(&gjid)
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;
        if let Some(bytes) = image_bytes {
            if bytes.is_empty() {
                return Err(AppError::InvalidRequest(
                    "group photo bytes must not be empty".to_string(),
                ));
            }
            let id = Uuid::new_v4().simple().to_string();
            group.photo_id = Some(id.clone());
            Ok(Some(id))
        } else {
            group.photo_id = None;
            Ok(None)
        }
    }

    async fn set_group_name(&self, group_jid: &str, name: &str) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let group = st
            .groups
            .get_mut(&gjid)
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;
        group.info.name = name.to_string();
        Ok(())
    }

    async fn set_group_topic(&self, group_jid: &str, topic: &str) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let group = st
            .groups
            .get_mut(&gjid)
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;
        group.info.topic = if topic.is_empty() {
            None
        } else {
            Some(topic.to_string())
        };
        Ok(())
    }

    async fn set_group_locked(&self, group_jid: &str, locked: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let group = st
            .groups
            .get_mut(&gjid)
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;
        group.info.is_locked = locked;
        Ok(())
    }

    async fn set_group_announce(&self, group_jid: &str, announce: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let group = st
            .groups
            .get_mut(&gjid)
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;
        group.info.is_announce = announce;
        Ok(())
    }

    async fn group_invite_link(&self, group_jid: &str, reset: bool) -> Result<String, AppError> {
        let _ = self.require_logged_in().await?;
        let gjid = normalize_jid(group_jid)?;
        let mut st = self.state.write().await;
        let old_code = st
            .groups
            .get(&gjid)
            .map(|g| g.invite_code.clone())
            .ok_or_else(|| AppError::NotFound(format!("group '{gjid}' not found")))?;
        let code = if reset {
            let new_code = format!("MOCKINV{}", self.seq.fetch_add(1, Ordering::Relaxed));
            st.invite_index.remove(&old_code);
            st.invite_index.insert(new_code.clone(), gjid.clone());
            if let Some(group) = st.groups.get_mut(&gjid) {
                group.invite_code = new_code.clone();
            }
            new_code
        } else {
            old_code
        };
        Ok(format!("https://chat.whatsapp.com/{code}"))
    }

    async fn list_newsletters(&self) -> Result<Vec<NewsletterInfoResult>, AppError> {
        let _ = self.require_logged_in().await?;
        let st = self.state.read().await;
        Ok(st
            .newsletters
            .values()
            .filter(|n| n.followed)
            .map(|n| n.info.clone())
            .collect())
    }

    async fn newsletter_info(
        &self,
        jid_or_invite: &str,
    ) -> Result<NewsletterInfoResult, AppError> {
        let _ = self.require_logged_in().await?;
        let st = self.state.read().await;
        if let Some(n) = st.newsletters.get(jid_or_invite) {
            return Ok(n.info.clone());
        }
        if let Some(n) = st
            .newsletters
            .values()
            .find(|n| n.info.invite_code.as_deref() == Some(jid_or_invite))
        {
            return Ok(n.info.clone());
        }
        Err(AppError::NotFound(format!(
            "newsletter '{jid_or_invite}' not found"
        )))
    }

    async fn follow_newsletter(&self, jid: &str, follow: bool) -> Result<(), AppError> {
        let _ = self.require_logged_in().await?;
        let njid = normalize_jid(jid)?;
        let mut st = self.state.write().await;
        let n = st
            .newsletters
            .get_mut(&njid)
            .ok_or_else(|| AppError::NotFound(format!("newsletter '{njid}' not found")))?;
        n.followed = follow;
        Ok(())
    }

    async fn newsletter_messages(
        &self,
        jid: &str,
        count: u32,
        before_server_id: Option<u64>,
    ) -> Result<Vec<NewsletterMessageResult>, AppError> {
        let _ = self.require_logged_in().await?;
        let njid = normalize_jid(jid)?;
        let st = self.state.read().await;
        let n = st
            .newsletters
            .get(&njid)
            .ok_or_else(|| AppError::NotFound(format!("newsletter '{njid}' not found")))?;
        let mut msgs: Vec<NewsletterMessageResult> = n
            .messages
            .iter()
            .filter(|m| before_server_id.is_none_or(|b| m.server_id < b))
            .cloned()
            .collect();
        msgs.truncate(count as usize);
        Ok(msgs)
    }
}

#[derive(Default)]
pub struct MockWhatsAppBackend {
    clients: RwLock<HashMap<String, Arc<MockDeviceClient>>>,
}

impl MockWhatsAppBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn get_device(&self, device_id: &str) -> Option<Arc<MockDeviceClient>> {
        self.clients.read().await.get(device_id).cloned()
    }

    pub async fn simulate_qr_scan(
        &self,
        device_id: &str,
        jid: &str,
        push_name: &str,
    ) -> Result<(), AppError> {
        let client = self
            .get_device(device_id)
            .await
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))?;
        client.simulate_qr_scan(jid, push_name).await
    }

    pub async fn simulate_pair_code_complete(
        &self,
        device_id: &str,
        jid: &str,
        push_name: &str,
    ) -> Result<(), AppError> {
        let client = self
            .get_device(device_id)
            .await
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))?;
        client.simulate_pair_code_complete(jid, push_name).await
    }

    pub async fn inject_incoming_event(
        &self,
        device_id: &str,
        event: BackendEvent,
    ) -> Result<(), AppError> {
        let client = self
            .get_device(device_id)
            .await
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))?;
        client.inject_event(event);
        Ok(())
    }

    pub async fn simulate_disconnect(
        &self,
        device_id: &str,
        reason: &str,
    ) -> Result<(), AppError> {
        let client = self
            .get_device(device_id)
            .await
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))?;
        client.simulate_disconnect(reason).await
    }

    pub async fn sent_messages(&self, device_id: &str) -> Vec<MockSentMessage> {
        match self.get_device(device_id).await {
            Some(c) => c.sent_messages().await,
            None => Vec::new(),
        }
    }

    pub async fn all_sent_messages(&self) -> Vec<MockSentMessage> {
        let clients: Vec<Arc<MockDeviceClient>> =
            self.clients.read().await.values().cloned().collect();
        let mut all = Vec::new();
        for c in clients {
            all.extend(c.sent_messages().await);
        }
        all
    }
}

#[async_trait]
impl WhatsAppBackend for MockWhatsAppBackend {
    async fn create_device_client(
        &self,
        device_id: &str,
        session_db_path: &Path,
        event_tx: broadcast::Sender<BackendEvent>,
    ) -> Result<Arc<dyn DeviceClient>, AppError> {
        if let Some(parent) = session_db_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        // Touch a lightweight session file marker so ordered session file cleanup tests
        // can also verify real `.db` file deletion when using MockWhatsAppBackend, and
        // reload any previously paired mock session JSON on reboot.
        let persisted = if session_db_path.exists() {
            tokio::fs::read(session_db_path)
                .await
                .ok()
                .and_then(|bytes| serde_json::from_slice::<PersistedMockSession>(&bytes).ok())
        } else {
            tokio::fs::write(session_db_path, b"mock-wa-session").await?;
            None
        };

        let client = Arc::new(MockDeviceClient::new(
            device_id.to_string(),
            session_db_path.to_path_buf(),
            event_tx,
            persisted,
        ));
        self.clients
            .write()
            .await
            .insert(device_id.to_string(), Arc::clone(&client));
        Ok(client)
    }
}
