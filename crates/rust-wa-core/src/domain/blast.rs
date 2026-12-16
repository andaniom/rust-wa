use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlastStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

impl BlastStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "queued" => Some(Self::Queued),
            "running" => Some(Self::Running),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "cancelled" => Some(Self::Cancelled),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlastRecipientStatus {
    Pending,
    Sending,
    Sent,
    Failed,
    Unknown,
    Cancelled,
}

impl BlastRecipientStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Sending => "sending",
            Self::Sent => "sent",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pending" => Some(Self::Pending),
            "sending" => Some(Self::Sending),
            "sent" => Some(Self::Sent),
            "failed" => Some(Self::Failed),
            "unknown" => Some(Self::Unknown),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum BlastMessageType {
    Text,
    Image,
    Video,
    File,
}

impl BlastMessageType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Video => "video",
            Self::File => "file",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "text" => Some(Self::Text),
            "image" => Some(Self::Image),
            "video" => Some(Self::Video),
            "file" | "document" => Some(Self::File),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BlastRecord {
    pub id: String,
    pub device_id: String,
    pub account: String,
    pub name: String,
    pub message_type: String,
    pub asset_json: String,
    pub request_hash: String,
    pub interval_seconds: i64,
    pub scheduled_at: String,
    pub status: String,
    pub last_error: String,
    pub pending: i64,
    pub sending: i64,
    pub sent: i64,
    pub failed: i64,
    pub unknown: i64,
    pub cancelled: i64,
    pub idempotency_key: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BlastRecipientRecord {
    pub blast_id: String,
    pub row_num: i64,
    pub phone: String,
    pub resolved_jid: Option<String>,
    pub message: String,
    pub status: String,
    pub message_id: String,
    pub last_error: String,
    pub sent_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BlastPreviewRow {
    pub row_num: i64,
    pub phone: String,
    pub resolved_jid: String,
    pub rendered_message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BlastPreviewResult {
    pub total_recipients: usize,
    pub skipped_duplicates: usize,
    pub preview: Vec<BlastPreviewRow>,
    pub sender_ref: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlastRecipientInput {
    pub row_num: i64,
    pub phone: String,
    pub resolved_jid: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateBlastInput {
    pub id: String,
    pub device_id: String,
    pub account: String,
    pub name: String,
    pub message_type: BlastMessageType,
    pub asset_json: String,
    pub request_hash: String,
    pub interval_seconds: i64,
    pub scheduled_at: String,
    pub idempotency_key: Option<String>,
    pub recipients: Vec<BlastRecipientInput>,
}

#[derive(Debug, Clone)]
pub struct ClaimedBlastRecipient {
    pub blast: BlastRecord,
    pub recipient: BlastRecipientRecord,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema, IntoParams)]
pub struct BlastListFilter {
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}
