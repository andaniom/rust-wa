use bytes::Bytes;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    File,
    Sticker,
}

impl MediaKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::File => "document",
            Self::Sticker => "sticker",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ChatPresenceAction {
    Start,
    Stop,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UploadedMediaMetadata {
    pub url: String,
    pub direct_path: String,
    pub media_key: Vec<u8>,
    pub file_sha256: Vec<u8>,
    pub file_enc_sha256: Vec<u8>,
    pub file_length: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendMessageOutcome {
    pub message_id: String,
    pub status: String,
    pub chat_jid: String,
    pub timestamp: String,
    #[serde(default, skip_serializing)]
    #[schema(ignore)]
    pub media: Option<UploadedMediaMetadata>,
}

#[derive(Debug, Clone)]
pub struct SendTextCmd {
    pub phone: String,
    pub message: String,
    pub reply_message_id: Option<String>,
    pub mentions: Vec<String>,
    pub is_forwarded: bool,
    pub duration_secs: Option<u32>,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SendMediaCmd {
    pub phone: String,
    pub kind: MediaKind,
    pub data: Bytes,
    pub filename: Option<String>,
    pub mime_type: String,
    pub caption: Option<String>,
    pub reply_message_id: Option<String>,
    pub view_once: bool,
    pub compress: bool,
    pub ptt: bool,
    pub is_forwarded: bool,
    pub duration_secs: Option<u32>,
    pub media_duration_secs: Option<u32>,
    pub reused_upload: Option<UploadedMediaMetadata>,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendContactCmd {
    pub phone: String,
    pub contact_name: String,
    pub contact_phone: String,
    #[serde(default)]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendLinkCmd {
    pub phone: String,
    pub link: String,
    pub caption: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendLocationCmd {
    pub phone: String,
    pub latitude: f64,
    pub longitude: f64,
    pub name: Option<String>,
    pub address: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendPollCmd {
    pub phone: String,
    pub question: String,
    pub options: Vec<String>,
    pub max_answer: Option<u32>,
    #[serde(default)]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InteractiveButton {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct InteractiveCard {
    pub title: String,
    pub body: Option<String>,
    pub footer: Option<String>,
    pub image_url: Option<String>,
    #[serde(default)]
    pub buttons: Vec<InteractiveButton>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendInteractiveCmd {
    pub phone: String,
    pub body: String,
    pub footer: Option<String>,
    #[serde(default)]
    pub buttons: Vec<InteractiveButton>,
    #[serde(default)]
    pub cards: Vec<InteractiveCard>,
    #[serde(default)]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaDownloadRef {
    pub message_id: String,
    pub chat_jid: String,
    pub media_type: String,
    pub url: String,
    pub direct_path: String,
    pub media_key: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_length: u64,
    pub mime_type: String,
    pub filename: String,
}

#[derive(Debug, Clone)]
pub struct DownloadedMedia {
    pub data: Bytes,
    pub mime_type: String,
    pub filename: String,
    pub media_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DownloadMediaResponse {
    pub message_id: String,
    pub chat_jid: String,
    pub media_type: String,
    pub mime_type: String,
    pub filename: String,
    pub file_length: usize,
    pub data_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendTextRequest {
    pub phone: String,
    pub message: String,
    pub reply_message_id: Option<String>,
    #[serde(default)]
    pub mentions: Vec<String>,
    #[serde(default)]
    pub is_forwarded: bool,
    pub duration: Option<u32>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendPresenceRequest {
    #[serde(rename = "type")]
    pub presence_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendChatPresenceRequest {
    pub phone: String,
    pub action: ChatPresenceAction,
}

#[derive(Debug, Clone, Default)]
pub struct MessageTargetContext {
    pub from_me: bool,
    pub participant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageTargetRequest {
    pub phone: String,
    #[serde(default)]
    pub from_me: Option<bool>,
    #[serde(default)]
    pub participant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageReactionRequest {
    pub phone: String,
    pub emoji: String,
    #[serde(default)]
    pub from_me: Option<bool>,
    #[serde(default)]
    pub participant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageUpdateRequest {
    pub phone: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessagePinRequest {
    pub phone: String,
    pub duration: Option<u32>,
    #[serde(default)]
    pub from_me: Option<bool>,
    #[serde(default)]
    pub participant: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageForwardRequest {
    pub phone: String,
    pub target_phone: String,
    #[serde(default)]
    pub force_reupload: bool,
}
