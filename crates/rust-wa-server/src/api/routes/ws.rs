use axum::extract::{Query, State, WebSocketUpgrade};
use axum::http::HeaderMap;
use axum::response::Response;
use rust_wa_core::domain::ApiResponse;
use rust_wa_core::error::AppError;
use rust_wa_workers::WsTicket;
use serde::Deserialize;
use utoipa::IntoParams;

use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct WsConnectQuery {
    pub device_id: Option<String>,
    pub ticket: Option<String>,
}

#[utoipa::path(
    post,
    path = "/ws/ticket",
    tag = "WebSocket",
    security(("basic_auth" = [])),
    responses(
        (status = 200, description = "Single-use 60s WebSocket auth ticket", body = inline(ApiResponse<WsTicket>))
    )
)]
pub async fn create_ws_ticket(State(state): State<AppState>) -> ApiResult<WsTicket> {
    let ticket = state.ws_hub.issue_ticket().await;
    Ok(ApiJson::ok("websocket ticket issued", ticket))
}

#[utoipa::path(
    get,
    path = "/ws",
    tag = "WebSocket",
    security(("basic_auth" = [])),
    params(WsConnectQuery),
    responses(
        (status = 101, description = "WebSocket upgrade for real-time WhatsApp events")
    )
)]
pub async fn ws_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<WsConnectQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiErrorResponse> {
    let auth_enabled = !state.config.parsed_basic_auth()?.is_empty();
    let has_auth_header = headers.contains_key(axum::http::header::AUTHORIZATION);

    if auth_enabled && !has_auth_header {
        let token = query.ticket.as_deref().unwrap_or("");
        if !state.ws_hub.consume_ticket(token).await {
            return Err(ApiErrorResponse(AppError::Unauthorized(
                "invalid or expired websocket ticket".to_string(),
            )));
        }
    } else if let Some(ticket) = query.ticket.as_deref().filter(|s| !s.trim().is_empty()) {
        // Consume single-use ticket even when auth is disabled so tickets are always single-use.
        let _ = state.ws_hub.consume_ticket(ticket).await;
    }

    let device_id = query.device_id.filter(|s| !s.trim().is_empty());
    let hub = state.ws_hub.clone();
    Ok(ws.on_upgrade(move |socket| async move {
        hub.handle_socket(socket, device_id).await;
    }))
}
