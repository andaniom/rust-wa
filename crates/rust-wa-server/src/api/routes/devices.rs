use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use rust_wa_core::domain::{
    ApiResponse, CreateDeviceRequest, DeviceInfoResponse, DeviceStatusSnapshot,
    DeviceWebhookConfigResponse, LoginCodeRequest, PairCodeResponse, QrLoginResponse,
    UpdateDeviceWebhookRequest,
};
use rust_wa_core::error::AppError;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use crate::api::response::{ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ListDevicesQuery {
    pub include_sender_ref: Option<bool>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct LoginCodeQuery {
    pub phone: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum WebhookEventsInput {
    List(Vec<String>),
    Csv(String),
}

impl WebhookEventsInput {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::List(v) => v,
            Self::Csv(s) => s
                .split(',')
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(ToString::to_string)
                .collect(),
        }
    }
}

fn deserialize_optional_nullable_string<'de, D>(
    deserializer: D,
) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(
        Option::<String>::deserialize(deserializer)?.unwrap_or_default(),
    ))
}

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
pub struct PatchDeviceWebhookBody {
    #[serde(default, deserialize_with = "deserialize_optional_nullable_string")]
    #[schema(value_type = Option<String>)]
    pub webhook_url: Option<String>,
    pub webhook_secret: Option<String>,
    pub webhook_events: Option<WebhookEventsInput>,
    pub webhook_headers: Option<HashMap<String, String>>,
    pub webhook_insecure_skip_verify: Option<bool>,
}

#[utoipa::path(
    get,
    path = "/devices",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(ListDevicesQuery),
    responses(
        (status = 200, description = "List registered devices", body = inline(ApiResponse<Vec<DeviceInfoResponse>>))
    )
)]
pub async fn list_devices(
    State(state): State<AppState>,
    Query(query): Query<ListDevicesQuery>,
) -> ApiResult<Vec<DeviceInfoResponse>> {
    let mut devices = state.device_manager.list_devices().await?;
    if query.include_sender_ref == Some(false) {
        for d in &mut devices {
            d.sender_ref = None;
        }
    }
    Ok(ApiJson::ok("devices listed", devices))
}

#[utoipa::path(
    post,
    path = "/devices",
    tag = "Devices",
    security(("basic_auth" = [])),
    request_body = CreateDeviceRequest,
    responses(
        (status = 200, description = "Created device slot", body = inline(ApiResponse<DeviceInfoResponse>))
    )
)]
pub async fn create_device(
    State(state): State<AppState>,
    AppJson(req): AppJson<CreateDeviceRequest>,
) -> ApiResult<DeviceInfoResponse> {
    let created = state.device_manager.create_device(req).await?;
    Ok(ApiJson::ok("device created", created))
}

#[utoipa::path(
    get,
    path = "/devices/{device_id}",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device info", body = inline(ApiResponse<DeviceInfoResponse>))
    )
)]
pub async fn get_device(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<DeviceInfoResponse> {
    let info = state.device_manager.get_device(&device_id).await?;
    Ok(ApiJson::ok("device info", info))
}

#[utoipa::path(
    delete,
    path = "/devices/{device_id}",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device deleted", body = inline(ApiResponse<serde_json::Value>))
    )
)]
pub async fn delete_device(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<serde_json::Value> {
    state.device_manager.delete_device(&device_id).await?;
    Ok(ApiJson::empty("device deleted"))
}

#[utoipa::path(
    get,
    path = "/devices/{device_id}/login",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "QR pairing payload", body = inline(ApiResponse<QrLoginResponse>))
    )
)]
pub async fn login_qr(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<QrLoginResponse> {
    let qr = state.device_manager.login_qr(&device_id).await?;
    Ok(ApiJson::ok("qr code generated", qr))
}

#[utoipa::path(
    post,
    path = "/devices/{device_id}/login/code",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(
        ("device_id" = String, Path, description = "Device ID"),
        LoginCodeQuery
    ),
    request_body(content = Option<LoginCodeRequest>, description = "Phone number for pairing code"),
    responses(
        (status = 200, description = "8-character pairing code", body = inline(ApiResponse<PairCodeResponse>))
    )
)]
pub async fn login_code(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
    Query(query): Query<LoginCodeQuery>,
    body: Option<AppJson<LoginCodeRequest>>,
) -> ApiResult<PairCodeResponse> {
    let phone = body
        .map(|AppJson(b)| b.phone)
        .filter(|p| !p.trim().is_empty())
        .or_else(|| query.phone.filter(|p| !p.trim().is_empty()))
        .ok_or_else(|| AppError::InvalidRequest("phone is required".to_string()))?;

    let pair_code = state
        .device_manager
        .login_with_code(&device_id, &phone)
        .await?;

    Ok(ApiJson::ok(
        "pairing code generated",
        PairCodeResponse {
            device_id,
            pair_code,
        },
    ))
}

#[utoipa::path(
    post,
    path = "/devices/{device_id}/logout",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device logged out", body = inline(ApiResponse<serde_json::Value>))
    )
)]
pub async fn logout_device(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<serde_json::Value> {
    state.device_manager.logout_device(&device_id).await?;
    Ok(ApiJson::empty("device logged out"))
}

#[utoipa::path(
    post,
    path = "/devices/{device_id}/reconnect",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device reconnected", body = inline(ApiResponse<DeviceStatusSnapshot>))
    )
)]
pub async fn reconnect_device(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<DeviceStatusSnapshot> {
    let snap = state.device_manager.reconnect_device(&device_id).await?;
    Ok(ApiJson::ok("device reconnected", snap))
}

#[utoipa::path(
    get,
    path = "/devices/{device_id}/status",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device live status", body = inline(ApiResponse<DeviceStatusSnapshot>))
    )
)]
pub async fn device_status(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<DeviceStatusSnapshot> {
    let snap = state.device_manager.status(&device_id).await?;
    Ok(ApiJson::ok("device status", snap))
}

#[utoipa::path(
    get,
    path = "/devices/{device_id}/webhook",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    responses(
        (status = 200, description = "Device webhook config", body = inline(ApiResponse<DeviceWebhookConfigResponse>))
    )
)]
pub async fn get_device_webhook(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
) -> ApiResult<DeviceWebhookConfigResponse> {
    let cfg = state.device_manager.get_webhook_config(&device_id).await?;
    Ok(ApiJson::ok("device webhook configuration", cfg))
}

#[utoipa::path(
    patch,
    path = "/devices/{device_id}/webhook",
    tag = "Devices",
    security(("basic_auth" = [])),
    params(("device_id" = String, Path, description = "Device ID")),
    request_body = PatchDeviceWebhookBody,
    responses(
        (status = 200, description = "Updated device webhook config", body = inline(ApiResponse<DeviceWebhookConfigResponse>))
    )
)]
pub async fn patch_device_webhook(
    State(state): State<AppState>,
    Path(device_id): Path<String>,
    AppJson(body): AppJson<PatchDeviceWebhookBody>,
) -> ApiResult<DeviceWebhookConfigResponse> {
    let req = UpdateDeviceWebhookRequest {
        webhook_url: body.webhook_url,
        webhook_secret: body.webhook_secret,
        webhook_events: body.webhook_events.map(WebhookEventsInput::into_vec),
        webhook_headers: body.webhook_headers,
        webhook_insecure_skip_verify: body.webhook_insecure_skip_verify,
    };
    let cfg = state
        .device_manager
        .update_webhook_config(&device_id, req)
        .await?;
    Ok(ApiJson::ok("device webhook updated", cfg))
}
