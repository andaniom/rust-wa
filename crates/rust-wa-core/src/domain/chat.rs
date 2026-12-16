use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ChatRecord {
    pub jid: String,
    pub device_id: String,
    pub name: String,
    pub last_message_time: String,
    pub ephemeral_expiration: u32,
    pub archived: bool,
    pub pinned: bool,
    pub unread_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessageRecord {
    pub id: String,
    pub chat_jid: String,
    pub device_id: String,
    pub sender: String,
    pub sender_name: String,
    pub content: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub is_starred: bool,
    pub is_pinned: bool,
    pub is_revoked: bool,
    pub media_type: String,
    pub filename: String,
    pub mime_type: String,
    pub url: String,
    pub direct_path: String,
    pub media_key: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_length: i64,
    pub context_metadata: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageReactionRecord {
    pub reactor_jid: String,
    pub emoji: String,
    pub is_from_me: bool,
    pub timestamp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageEditRecord {
    pub edit_event_id: String,
    pub editor: String,
    pub previous_content: String,
    pub new_content: String,
    pub edited_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageDetail {
    pub id: String,
    pub chat_jid: String,
    pub device_id: String,
    pub sender: String,
    pub sender_name: String,
    pub content: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub is_starred: bool,
    pub is_pinned: bool,
    pub is_revoked: bool,
    pub media_type: String,
    pub filename: String,
    pub mime_type: String,
    pub file_length: i64,
    pub context: serde_json::Value,
    #[serde(default)]
    pub reactions: Vec<MessageReactionRecord>,
    #[serde(default)]
    pub edits: Vec<MessageEditRecord>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema, IntoParams)]
pub struct ChatListFilter {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub search: Option<String>,
    pub has_media: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema, IntoParams)]
pub struct ChatMessagesFilter {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub media_only: Option<bool>,
    pub is_from_me: Option<bool>,
    pub search: Option<String>,
}
