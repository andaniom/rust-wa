use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use rust_wa_core::db::webhooks::WebhookRepo;
use rust_wa_core::domain::{
    ApiResponse, Paginated, WebhookDeliveryFilter, WebhookDeliveryRecord, WebhookTestRequest,
};

use crate::api::middleware::extract_candidate_device_id;
use crate::api::response::{ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[utoipa::path(
    get,
    path = "/webhooks/deliveries",
    tag = "Webhooks",
    security(("basic_auth" = [])),
    params(WebhookDeliveryFilter),
    responses(
        (status = 200, description = "Paginated webhook delivery audit log", body = inline(ApiResponse<Paginated<WebhookDeliveryRecord>>))
    )
)]
pub async fn list_deliveries(
    State(state): State<AppState>,
    Query(filter): Query<WebhookDeliveryFilter>,
) -> ApiResult<Paginated<WebhookDeliveryRecord>> {
    let page = WebhookRepo::list(&state.pool, &filter).await?;
    Ok(ApiJson::ok("webhook deliveries listed", page))
}

#[utoipa::path(
    post,
    path = "/webhooks/test",
    tag = "Webhooks",
    security(("basic_auth" = [])),
    params(
        WebhookDeliveryFilter,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID override")
    ),
    request_body(content = Option<WebhookTestRequest>, description = "Optional webhook override URL/secret"),
    responses(
        (status = 200, description = "Test webhook delivery record", body = inline(ApiResponse<WebhookDeliveryRecord>))
    )
)]
pub async fn test_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WebhookDeliveryFilter>,
    body: Option<AppJson<WebhookTestRequest>>,
) -> ApiResult<WebhookDeliveryRecord> {
    let candidate = extract_candidate_device_id(&headers, query.device_id.as_deref());
    let req = body.map(|AppJson(b)| b).unwrap_or_default();
    let record = state
        .webhook_dispatcher
        .dispatch_test_webhook(candidate.as_deref(), req)
        .await?;
    Ok(ApiJson::ok("test webhook dispatched", record))
}

#[utoipa::path(
    post,
    path = "/webhooks/deliveries/{id}/replay",
    tag = "Webhooks",
    security(("basic_auth" = [])),
    params(("id" = String, Path, description = "Webhook delivery ID")),
    responses(
        (status = 200, description = "Re-queued webhook delivery", body = inline(ApiResponse<WebhookDeliveryRecord>))
    )
)]
pub async fn replay_delivery(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> ApiResult<WebhookDeliveryRecord> {
    let record = state.webhook_dispatcher.replay_delivery(&id).await?;
    Ok(ApiJson::ok("webhook delivery re-queued", record))
}
