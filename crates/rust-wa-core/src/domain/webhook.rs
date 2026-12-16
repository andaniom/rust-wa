use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WebhookDeliveryStatus {
    Pending,
    Delivered,
    Failed,
}

impl WebhookDeliveryStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Delivered => "delivered",
            Self::Failed => "failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookEnvelope {
    pub event: String,
    pub device_id: String,
    pub device_jid: String,
    pub timestamp: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookDeliveryRecord {
    pub id: String,
    pub device_id: String,
    pub event_type: String,
    pub target_url: String,
    pub payload_json: String,
    pub status: String,
    pub attempts: i64,
    pub max_attempts: i64,
    pub http_status: Option<i64>,
    pub response_body: String,
    pub last_error: String,
    pub next_attempt_at: String,
    pub delivered_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct CreateWebhookDeliveryInput {
    pub id: String,
    pub device_id: String,
    pub event_type: String,
    pub target_url: String,
    pub payload_json: String,
    pub max_attempts: i64,
    pub next_attempt_at: String,
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema, IntoParams)]
pub struct WebhookDeliveryFilter {
    pub device_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
pub struct WebhookTestRequest {
    pub url: Option<String>,
    pub secret: Option<String>,
}
