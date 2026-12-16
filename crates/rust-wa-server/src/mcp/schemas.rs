use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppAppInput {
    /// Action: status | login_qr | login_code | logout | reconnect | list_devices | create_device | get_device | delete_device | get_device_webhook | patch_device_webhook | webhook_deliveries | webhook_test | webhook_replay
    pub action: String,
    /// Target device ID (required for multi-device setups except list_devices/create_device)
    pub device_id: Option<String>,
    /// Display name for create_device
    pub display_name: Option<String>,
    /// Phone number for login_code
    pub phone: Option<String>,
    /// Optional webhook URL for create_device / patch_device_webhook
    pub webhook_url: Option<String>,
    /// Optional webhook HMAC secret for create_device / patch_device_webhook / webhook_test
    pub webhook_secret: Option<String>,
    /// Optional webhook event filter list for create_device / patch_device_webhook
    pub webhook_events: Option<Vec<String>>,
    /// Optional custom webhook headers for create_device / patch_device_webhook
    pub webhook_headers: Option<HashMap<String, String>>,
    /// Optional insecure TLS flag for create_device / patch_device_webhook
    pub webhook_insecure_skip_verify: Option<bool>,
    /// Webhook delivery ID for webhook_replay
    pub delivery_id: Option<String>,
    /// Target URL override for webhook_test
    pub url: Option<String>,
    /// Status filter for webhook_deliveries
    pub status: Option<String>,
    /// Pagination limit for webhook_deliveries
    pub limit: Option<i64>,
    /// Pagination offset for webhook_deliveries
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppSendInput {
    /// Type: text | image | video | audio | document | sticker | location | contact | poll | link | interactive | presence | chat_presence
    #[serde(rename = "type")]
    pub send_type: String,
    /// Optional device ID (uses single-device fallback when omitted)
    pub device_id: Option<String>,
    /// Target phone number or WhatsApp JID
    pub phone: Option<String>,
    /// Text message body or interactive body
    pub message: Option<String>,
    /// Caption for media or link
    pub caption: Option<String>,
    /// Remote HTTP/HTTPS URL for media (SSRF-validated)
    pub media_url: Option<String>,
    /// Base64-encoded media bytes
    pub content_base64: Option<String>,
    /// Filename for document/media
    pub filename: Option<String>,
    /// MIME type override
    pub mime_type: Option<String>,
    /// Reply-to message ID
    pub reply_message_id: Option<String>,
    /// Mentioned JIDs
    #[serde(default)]
    pub mentions: Vec<String>,
    /// Mark as forwarded
    #[serde(default)]
    pub is_forwarded: bool,
    /// Send media as view-once
    #[serde(default)]
    pub view_once: bool,
    /// Compress image media (default true)
    #[serde(default = "default_true")]
    pub compress: bool,
    /// Send audio as PTT voice note
    #[serde(default)]
    pub ptt: bool,
    /// Ephemeral disappearing duration in seconds
    pub duration: Option<u32>,
    /// Audio/video playback duration in seconds
    pub media_duration: Option<u32>,
    /// Latitude for location
    pub latitude: Option<f64>,
    /// Longitude for location
    pub longitude: Option<f64>,
    /// Location name or contact name
    pub name: Option<String>,
    /// Location address
    pub address: Option<String>,
    /// Contact phone for contact card
    pub contact_phone: Option<String>,
    /// URL for link send
    pub link: Option<String>,
    /// Poll question
    pub question: Option<String>,
    /// Poll options
    #[serde(default)]
    pub options: Vec<String>,
    /// Max selectable poll options
    pub max_answer: Option<u32>,
    /// Footer for interactive message
    pub footer: Option<String>,
    /// Interactive buttons: [{"id":"...","title":"..."}]
    #[serde(default)]
    pub buttons: Vec<McpInteractiveButton>,
    /// Interactive carousel cards
    #[serde(default)]
    pub cards: Vec<McpInteractiveCard>,
    /// Presence type ("available"|"unavailable") or chat_presence action ("start"|"stop")
    pub action: Option<String>,
    /// Optional scheduled execution time (RFC3339 or YYYY-MM-DDTHH:MM:SS)
    pub scheduled_at: Option<String>,
    /// IANA timezone (default UTC)
    pub timezone: Option<String>,
    /// Recurrence: once | daily | weekly | monthly
    pub recurrence: Option<String>,
    /// Weekly recurrence weekdays (0=Sun..6=Sat or 1..7)
    #[serde(default)]
    pub weekdays: Vec<u32>,
    /// Monthly recurrence day of month (1..=31)
    pub day_of_month: Option<u32>,
    /// Optional recurrence end timestamp
    pub end_at: Option<String>,
    /// Optional maximum occurrence count
    pub occurrence_limit: Option<u32>,
    /// Optional idempotency key (24h TTL)
    pub idempotency_key: Option<String>,
}

impl Default for WhatsAppSendInput {
    fn default() -> Self {
        Self {
            send_type: String::new(),
            device_id: None,
            phone: None,
            message: None,
            caption: None,
            media_url: None,
            content_base64: None,
            filename: None,
            mime_type: None,
            reply_message_id: None,
            mentions: Vec::new(),
            is_forwarded: false,
            view_once: false,
            compress: true,
            ptt: false,
            duration: None,
            media_duration: None,
            latitude: None,
            longitude: None,
            name: None,
            address: None,
            contact_phone: None,
            link: None,
            question: None,
            options: Vec::new(),
            max_answer: None,
            footer: None,
            buttons: Vec::new(),
            cards: Vec::new(),
            action: None,
            scheduled_at: None,
            timezone: None,
            recurrence: None,
            weekdays: Vec::new(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            idempotency_key: None,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct McpInteractiveButton {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct McpInteractiveCard {
    pub title: String,
    pub body: Option<String>,
    pub footer: Option<String>,
    pub image_url: Option<String>,
    #[serde(default)]
    pub buttons: Vec<McpInteractiveButton>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppScheduleInput {
    /// Action: list | get | pause | resume | cancel
    pub action: String,
    pub device_id: Option<String>,
    pub schedule_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppBlastInput {
    /// Action: preview | create | list | get | recipients | pause | resume | cancel
    pub action: String,
    pub device_id: Option<String>,
    pub blast_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    /// Raw CSV content for preview/create
    pub recipients_csv: Option<String>,
    /// Campaign name for preview/create
    pub name: Option<String>,
    /// Message type: text | image | video | file
    pub message_type: Option<String>,
    /// Message template with {{column}} placeholders
    pub template: Option<String>,
    /// Delay interval in seconds (2..=60) for create
    pub interval_seconds: Option<i64>,
    /// Sender verification token returned by preview
    pub sender_ref: Option<String>,
    /// Remote media URL for image/video/file blasts
    pub media_url: Option<String>,
    /// Base64 media content for image/video/file blasts
    pub content_base64: Option<String>,
    /// Optional media filename
    pub filename: Option<String>,
    /// Optional media MIME type
    pub mime_type: Option<String>,
    /// Optional scheduled execution time
    pub scheduled_at: Option<String>,
    /// IANA timezone (default UTC)
    pub timezone: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppMessageInput {
    /// Action: react | revoke | delete | edit | read | played | star | unstar | pin | unpin | forward | download
    pub action: String,
    pub device_id: Option<String>,
    pub message_id: String,
    /// Chat JID or phone number
    pub phone: Option<String>,
    /// Emoji for react
    pub emoji: Option<String>,
    /// New text for edit
    pub message: Option<String>,
    /// Pin duration in seconds
    pub duration: Option<u32>,
    /// Target JID/phone for forward
    pub target_phone: Option<String>,
    /// Optional explicit from_me flag override
    pub from_me: Option<bool>,
    /// Optional explicit group participant JID override
    pub participant: Option<String>,
    /// Force re-upload when forwarding media
    #[serde(default)]
    pub force_reupload: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppChatInput {
    /// Action: list_chats | list_contacts | get_messages | archive | unarchive | pin | unpin | read | unread | set_disappearing | request_history
    pub action: String,
    pub device_id: Option<String>,
    pub chat_jid: Option<String>,
    pub search: Option<String>,
    pub has_media: Option<bool>,
    pub archived: Option<bool>,
    pub media_only: Option<bool>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub is_from_me: Option<bool>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    /// Disappearing timer seconds (0, 86400, 604800, 7776000)
    pub timer_seconds: Option<u32>,
    /// Oldest message ID for request_history
    pub oldest_message_id: Option<String>,
    /// Whether oldest_message_id was sent by self for request_history
    pub oldest_from_me: Option<bool>,
    /// History count for request_history
    pub count: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppGroupInput {
    /// Action: list | info | create | leave | add_participants | remove_participants | promote | demote | set_name | set_topic | set_locked | set_announce | set_photo | export_participants | invite_link | join_with_link | info_from_link | list_requests | approve_requests | reject_requests
    pub action: String,
    pub device_id: Option<String>,
    pub group_id: Option<String>,
    pub title: Option<String>,
    pub name: Option<String>,
    pub topic: Option<String>,
    pub link: Option<String>,
    #[serde(default)]
    pub participants: Vec<String>,
    pub locked: Option<bool>,
    pub announce: Option<bool>,
    pub reset: Option<bool>,
    pub with_participants: Option<bool>,
    /// Base64 photo bytes for set_photo (omit both photo_base64 and media_url to clear)
    pub photo_base64: Option<String>,
    /// Remote photo URL for set_photo
    pub media_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppUserInput {
    /// Action: info | avatar | set_avatar | check | privacy | blocklist | block | unblock | set_pushname | business_profile | subscribe_presence
    pub action: String,
    pub device_id: Option<String>,
    /// Phone number, JID, or comma-separated phones for check
    pub phone: Option<String>,
    pub is_preview: Option<bool>,
    pub is_community: Option<bool>,
    pub push_name: Option<String>,
    /// Base64 avatar image bytes for set_avatar
    pub content_base64: Option<String>,
    /// Remote avatar image URL for set_avatar
    pub media_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, JsonSchema)]
pub struct WhatsAppNewsletterInput {
    /// Action: list | info | follow | unfollow | messages
    pub action: String,
    pub device_id: Option<String>,
    pub newsletter_id: Option<String>,
    pub invite: Option<String>,
    pub count: Option<u32>,
    pub before: Option<u64>,
}
