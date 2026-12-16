use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::domain::webhook::WebhookEnvelope;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageEventPayload {
    pub device_id: String,
    pub device_jid: String,
    pub timestamp: String,
    pub id: String,
    pub chat_id: String,
    pub from: String,
    pub from_name: String,
    pub is_from_me: bool,
    pub body: String,
    pub media_type: String,
    pub filename: String,
    pub mime_type: String,
    pub url: String,
    pub direct_path: String,
    pub media_key: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_length: i64,
    pub context_metadata: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(tag = "event", content = "data")]
pub enum BackendEvent {
    #[serde(rename = "device.qr")]
    DeviceQr {
        device_id: String,
        device_jid: String,
        timestamp: String,
        qr_code: String,
        qr_image_base64: String,
        expires_in_secs: u64,
    },
    #[serde(rename = "device.pair_code")]
    DevicePairCode {
        device_id: String,
        device_jid: String,
        timestamp: String,
        pair_code: String,
    },
    #[serde(rename = "device.paired")]
    DevicePaired {
        device_id: String,
        device_jid: String,
        ad_jid: String,
        push_name: String,
        timestamp: String,
    },
    #[serde(rename = "device.connected")]
    DeviceConnected {
        device_id: String,
        device_jid: String,
        timestamp: String,
    },
    #[serde(rename = "device.disconnected")]
    DeviceDisconnected {
        device_id: String,
        device_jid: String,
        reason: String,
        timestamp: String,
    },
    #[serde(rename = "device.logged_out")]
    DeviceLoggedOut {
        device_id: String,
        device_jid: String,
        reason: String,
        timestamp: String,
    },
    #[serde(rename = "message")]
    Message(Box<MessageEventPayload>),
    #[serde(rename = "message.reaction")]
    MessageReaction {
        device_id: String,
        device_jid: String,
        timestamp: String,
        message_id: String,
        chat_id: String,
        from: String,
        emoji: String,
        is_from_me: bool,
    },
    #[serde(rename = "message.revoked")]
    MessageRevoked {
        device_id: String,
        device_jid: String,
        timestamp: String,
        message_id: String,
        chat_id: String,
        from: String,
        is_from_me: bool,
    },
    #[serde(rename = "message.edited")]
    MessageEdited {
        device_id: String,
        device_jid: String,
        timestamp: String,
        original_message_id: String,
        edit_event_id: String,
        chat_id: String,
        from: String,
        new_body: String,
    },
    #[serde(rename = "message.ack")]
    MessageAck {
        device_id: String,
        device_jid: String,
        timestamp: String,
        chat_id: String,
        from: String,
        message_ids: Vec<String>,
        ack_type: String,
    },
    #[serde(rename = "message.deleted")]
    MessageDeleted {
        device_id: String,
        device_jid: String,
        timestamp: String,
        message_id: String,
        chat_id: String,
    },
    #[serde(rename = "chat_presence")]
    ChatPresence {
        device_id: String,
        device_jid: String,
        timestamp: String,
        chat_id: String,
        from: String,
        state: String,
        media: String,
    },
    #[serde(rename = "presence")]
    Presence {
        device_id: String,
        device_jid: String,
        timestamp: String,
        from: String,
        unavailable: bool,
        last_seen: Option<String>,
    },
    #[serde(rename = "group.participants")]
    GroupParticipants {
        device_id: String,
        device_jid: String,
        timestamp: String,
        group_id: String,
        actor: Option<String>,
        action: String,
        participants: Vec<String>,
    },
    #[serde(rename = "group.info")]
    GroupInfo {
        device_id: String,
        device_jid: String,
        timestamp: String,
        group_id: String,
        name: Option<String>,
        topic: Option<String>,
        locked: Option<bool>,
        announce: Option<bool>,
    },
    #[serde(rename = "group.joined")]
    GroupJoined {
        device_id: String,
        device_jid: String,
        timestamp: String,
        group_id: String,
        name: String,
    },
    #[serde(rename = "call.offer")]
    CallOffer {
        device_id: String,
        device_jid: String,
        timestamp: String,
        call_id: String,
        from: String,
        is_video: bool,
    },
    #[serde(rename = "newsletter.joined")]
    NewsletterJoined {
        device_id: String,
        device_jid: String,
        timestamp: String,
        newsletter_id: String,
        name: String,
    },
    #[serde(rename = "newsletter.left")]
    NewsletterLeft {
        device_id: String,
        device_jid: String,
        timestamp: String,
        newsletter_id: String,
    },
    #[serde(rename = "newsletter.message")]
    NewsletterMessage {
        device_id: String,
        device_jid: String,
        timestamp: String,
        newsletter_id: String,
        server_id: u64,
        body: String,
    },
    #[serde(rename = "webhook.test")]
    WebhookTest {
        device_id: String,
        device_jid: String,
        timestamp: String,
        payload: serde_json::Value,
    },
}

impl BackendEvent {
    pub fn event_name(&self) -> &'static str {
        match self {
            Self::DeviceQr { .. } => "device.qr",
            Self::DevicePairCode { .. } => "device.pair_code",
            Self::DevicePaired { .. } => "device.paired",
            Self::DeviceConnected { .. } => "device.connected",
            Self::DeviceDisconnected { .. } => "device.disconnected",
            Self::DeviceLoggedOut { .. } => "device.logged_out",
            Self::Message { .. } => "message",
            Self::MessageReaction { .. } => "message.reaction",
            Self::MessageRevoked { .. } => "message.revoked",
            Self::MessageEdited { .. } => "message.edited",
            Self::MessageAck { .. } => "message.ack",
            Self::MessageDeleted { .. } => "message.deleted",
            Self::ChatPresence { .. } => "chat_presence",
            Self::Presence { .. } => "presence",
            Self::GroupParticipants { .. } => "group.participants",
            Self::GroupInfo { .. } => "group.info",
            Self::GroupJoined { .. } => "group.joined",
            Self::CallOffer { .. } => "call.offer",
            Self::NewsletterJoined { .. } => "newsletter.joined",
            Self::NewsletterLeft { .. } => "newsletter.left",
            Self::NewsletterMessage { .. } => "newsletter.message",
            Self::WebhookTest { .. } => "webhook.test",
        }
    }

    pub fn device_id(&self) -> &str {
        match self {
            Self::Message(m) => &m.device_id,
            Self::DeviceQr { device_id, .. }
            | Self::DevicePairCode { device_id, .. }
            | Self::DevicePaired { device_id, .. }
            | Self::DeviceConnected { device_id, .. }
            | Self::DeviceDisconnected { device_id, .. }
            | Self::DeviceLoggedOut { device_id, .. }
            | Self::MessageReaction { device_id, .. }
            | Self::MessageRevoked { device_id, .. }
            | Self::MessageEdited { device_id, .. }
            | Self::MessageAck { device_id, .. }
            | Self::MessageDeleted { device_id, .. }
            | Self::ChatPresence { device_id, .. }
            | Self::Presence { device_id, .. }
            | Self::GroupParticipants { device_id, .. }
            | Self::GroupInfo { device_id, .. }
            | Self::GroupJoined { device_id, .. }
            | Self::CallOffer { device_id, .. }
            | Self::NewsletterJoined { device_id, .. }
            | Self::NewsletterLeft { device_id, .. }
            | Self::NewsletterMessage { device_id, .. }
            | Self::WebhookTest { device_id, .. } => device_id,
        }
    }

    pub fn device_jid(&self) -> &str {
        match self {
            Self::Message(m) => &m.device_jid,
            Self::DeviceQr { device_jid, .. }
            | Self::DevicePairCode { device_jid, .. }
            | Self::DevicePaired { device_jid, .. }
            | Self::DeviceConnected { device_jid, .. }
            | Self::DeviceDisconnected { device_jid, .. }
            | Self::DeviceLoggedOut { device_jid, .. }
            | Self::MessageReaction { device_jid, .. }
            | Self::MessageRevoked { device_jid, .. }
            | Self::MessageEdited { device_jid, .. }
            | Self::MessageAck { device_jid, .. }
            | Self::MessageDeleted { device_jid, .. }
            | Self::ChatPresence { device_jid, .. }
            | Self::Presence { device_jid, .. }
            | Self::GroupParticipants { device_jid, .. }
            | Self::GroupInfo { device_jid, .. }
            | Self::GroupJoined { device_jid, .. }
            | Self::CallOffer { device_jid, .. }
            | Self::NewsletterJoined { device_jid, .. }
            | Self::NewsletterLeft { device_jid, .. }
            | Self::NewsletterMessage { device_jid, .. }
            | Self::WebhookTest { device_jid, .. } => device_jid,
        }
    }

    pub fn timestamp(&self) -> &str {
        match self {
            Self::Message(m) => &m.timestamp,
            Self::DeviceQr { timestamp, .. }
            | Self::DevicePairCode { timestamp, .. }
            | Self::DevicePaired { timestamp, .. }
            | Self::DeviceConnected { timestamp, .. }
            | Self::DeviceDisconnected { timestamp, .. }
            | Self::DeviceLoggedOut { timestamp, .. }
            | Self::MessageReaction { timestamp, .. }
            | Self::MessageRevoked { timestamp, .. }
            | Self::MessageEdited { timestamp, .. }
            | Self::MessageAck { timestamp, .. }
            | Self::MessageDeleted { timestamp, .. }
            | Self::ChatPresence { timestamp, .. }
            | Self::Presence { timestamp, .. }
            | Self::GroupParticipants { timestamp, .. }
            | Self::GroupInfo { timestamp, .. }
            | Self::GroupJoined { timestamp, .. }
            | Self::CallOffer { timestamp, .. }
            | Self::NewsletterJoined { timestamp, .. }
            | Self::NewsletterLeft { timestamp, .. }
            | Self::NewsletterMessage { timestamp, .. }
            | Self::WebhookTest { timestamp, .. } => timestamp,
        }
    }

    /// JIDs associated with the event for ignore-JID filtering (`@g.us`, `@s.whatsapp.net`, `@lid`, exact).
    pub fn related_jids(&self) -> Vec<&str> {
        match self {
            Self::Message(m) => vec![m.chat_id.as_str(), m.from.as_str()],
            Self::MessageReaction { chat_id, from, .. }
            | Self::MessageRevoked { chat_id, from, .. }
            | Self::MessageEdited { chat_id, from, .. }
            | Self::MessageAck { chat_id, from, .. }
            | Self::ChatPresence { chat_id, from, .. } => vec![chat_id.as_str(), from.as_str()],
            Self::MessageDeleted { chat_id, .. } => vec![chat_id.as_str()],
            Self::Presence { from, .. } | Self::CallOffer { from, .. } => vec![from.as_str()],
            Self::GroupParticipants { group_id, .. }
            | Self::GroupInfo { group_id, .. }
            | Self::GroupJoined { group_id, .. } => vec![group_id.as_str()],
            Self::NewsletterJoined { newsletter_id, .. }
            | Self::NewsletterLeft { newsletter_id, .. }
            | Self::NewsletterMessage { newsletter_id, .. } => vec![newsletter_id.as_str()],
            _ => Vec::new(),
        }
    }

    /// Whether this event is an ephemeral pairing event intended for WebSocket/UI only (not webhooks).
    pub fn is_ephemeral_auth_event(&self) -> bool {
        matches!(self, Self::DeviceQr { .. } | Self::DevicePairCode { .. })
    }

    /// Convert to canonical GOWA `{ event, device_id, device_jid, timestamp, payload }` envelope.
    pub fn to_envelope(&self) -> WebhookEnvelope {
        let payload = match self {
            Self::DeviceQr {
                qr_code,
                qr_image_base64,
                expires_in_secs,
                ..
            } => serde_json::json!({
                "qr_code": qr_code,
                "qr_image_base64": qr_image_base64,
                "expires_in_secs": expires_in_secs,
            }),
            Self::DevicePairCode { pair_code, .. } => serde_json::json!({
                "pair_code": pair_code,
            }),
            Self::DevicePaired {
                ad_jid, push_name, ..
            } => serde_json::json!({
                "ad_jid": ad_jid,
                "push_name": push_name,
            }),
            Self::DeviceConnected { .. } => serde_json::json!({ "connected": true }),
            Self::DeviceDisconnected { reason, .. } => serde_json::json!({ "reason": reason }),
            Self::DeviceLoggedOut { reason, .. } => serde_json::json!({ "reason": reason }),
            Self::Message(m) => serde_json::json!({
                "id": m.id,
                "chat_id": m.chat_id,
                "from": m.from,
                "from_name": m.from_name,
                "timestamp": m.timestamp,
                "is_from_me": m.is_from_me,
                "body": m.body,
                "media_type": m.media_type,
                "filename": m.filename,
                "mime_type": m.mime_type,
                "file_length": m.file_length,
                "context": m.context_metadata,
            }),
            Self::MessageReaction {
                message_id,
                chat_id,
                from,
                emoji,
                is_from_me,
                ..
            } => serde_json::json!({
                "message_id": message_id,
                "chat_id": chat_id,
                "from": from,
                "emoji": emoji,
                "is_from_me": is_from_me,
            }),
            Self::MessageRevoked {
                message_id,
                chat_id,
                from,
                is_from_me,
                ..
            } => serde_json::json!({
                "message_id": message_id,
                "chat_id": chat_id,
                "from": from,
                "is_from_me": is_from_me,
            }),
            Self::MessageEdited {
                original_message_id,
                edit_event_id,
                chat_id,
                from,
                new_body,
                ..
            } => serde_json::json!({
                "original_message_id": original_message_id,
                "edit_event_id": edit_event_id,
                "chat_id": chat_id,
                "from": from,
                "new_body": new_body,
            }),
            Self::MessageAck {
                chat_id,
                from,
                message_ids,
                ack_type,
                ..
            } => serde_json::json!({
                "chat_id": chat_id,
                "from": from,
                "message_ids": message_ids,
                "ack_type": ack_type,
            }),
            Self::MessageDeleted {
                message_id,
                chat_id,
                ..
            } => serde_json::json!({
                "message_id": message_id,
                "chat_id": chat_id,
            }),
            Self::ChatPresence {
                chat_id,
                from,
                state,
                media,
                ..
            } => serde_json::json!({
                "chat_id": chat_id,
                "from": from,
                "state": state,
                "media": media,
            }),
            Self::Presence {
                from,
                unavailable,
                last_seen,
                ..
            } => serde_json::json!({
                "from": from,
                "unavailable": unavailable,
                "last_seen": last_seen,
            }),
            Self::GroupParticipants {
                group_id,
                actor,
                action,
                participants,
                ..
            } => serde_json::json!({
                "group_id": group_id,
                "actor": actor,
                "action": action,
                "participants": participants,
            }),
            Self::GroupInfo {
                group_id,
                name,
                topic,
                locked,
                announce,
                ..
            } => serde_json::json!({
                "group_id": group_id,
                "name": name,
                "topic": topic,
                "locked": locked,
                "announce": announce,
            }),
            Self::GroupJoined { group_id, name, .. } => serde_json::json!({
                "group_id": group_id,
                "name": name,
            }),
            Self::CallOffer {
                call_id,
                from,
                is_video,
                ..
            } => serde_json::json!({
                "call_id": call_id,
                "from": from,
                "is_video": is_video,
            }),
            Self::NewsletterJoined {
                newsletter_id,
                name,
                ..
            } => serde_json::json!({
                "newsletter_id": newsletter_id,
                "name": name,
            }),
            Self::NewsletterLeft { newsletter_id, .. } => serde_json::json!({
                "newsletter_id": newsletter_id,
            }),
            Self::NewsletterMessage {
                newsletter_id,
                server_id,
                body,
                ..
            } => serde_json::json!({
                "newsletter_id": newsletter_id,
                "server_id": server_id,
                "body": body,
            }),
            Self::WebhookTest { payload, .. } => payload.clone(),
        };

        WebhookEnvelope {
            event: self.event_name().to_string(),
            device_id: self.device_id().to_string(),
            device_jid: self.device_jid().to_string(),
            timestamp: self.timestamp().to_string(),
            payload,
        }
    }
}
