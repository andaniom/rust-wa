use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NewsletterInfoResult {
    pub jid: String,
    pub name: String,
    pub description: Option<String>,
    pub subscriber_count: u64,
    pub verification: Option<String>,
    pub invite_code: Option<String>,
    pub state: Option<String>,
    pub role: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct NewsletterMessageResult {
    pub server_id: u64,
    pub timestamp: String,
    pub message_type: String,
    pub text: Option<String>,
    pub views: u64,
    pub reactions_count: u64,
}
