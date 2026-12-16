use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeviceRecord {
    pub device_id: String,
    pub display_name: String,
    pub jid: String,
    pub ad_jid: String,
    pub push_name: String,
    pub webhook_url: Option<String>,
    pub webhook_secret: String,
    pub webhook_events: String,
    pub webhook_headers: String,
    pub webhook_insecure_skip_verify: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct DeviceStatusSnapshot {
    pub device_id: String,
    pub is_connected: bool,
    pub is_logged_in: bool,
    pub jid: String,
    pub ad_jid: String,
    pub push_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct QrLoginResponse {
    pub device_id: String,
    pub qr_code: String,
    pub qr_link: String,
    pub qr_image_base64: String,
    pub qr_duration: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct PairCodeResponse {
    pub device_id: String,
    pub pair_code: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
pub struct LoginCodeRequest {
    pub phone: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
pub struct CreateDeviceRequest {
    pub device_id: Option<String>,
    pub display_name: Option<String>,
    pub webhook_url: Option<String>,
    pub webhook_secret: Option<String>,
    pub webhook_events: Option<Vec<String>>,
    pub webhook_headers: Option<HashMap<String, String>>,
    pub webhook_insecure_skip_verify: Option<bool>,
    /// Rejected if non-empty because `whatsapp-rust-tokio-transport` does not implement proxy protocols.
    pub proxy_url: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
pub struct UpdateDeviceWebhookRequest {
    pub webhook_url: Option<String>,
    pub webhook_secret: Option<String>,
    pub webhook_events: Option<Vec<String>>,
    pub webhook_headers: Option<HashMap<String, String>>,
    pub webhook_insecure_skip_verify: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeviceWebhookConfigResponse {
    pub device_id: String,
    pub webhook_url: Option<String>,
    pub webhook_secret_set: bool,
    pub webhook_events: Vec<String>,
    pub webhook_headers_set: bool,
    pub webhook_header_names: Vec<String>,
    pub webhook_insecure_skip_verify: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeviceInfoResponse {
    pub device_id: String,
    pub display_name: String,
    pub jid: String,
    pub ad_jid: String,
    pub push_name: String,
    pub is_connected: bool,
    pub is_logged_in: bool,
    pub webhook_url: Option<String>,
    pub webhook_secret_set: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sender_ref: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}
