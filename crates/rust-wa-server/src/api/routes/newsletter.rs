use axum::extract::{Query, State};
use axum::http::HeaderMap;
use rust_wa_core::domain::{
    ApiResponse, NewsletterInfoResult, NewsletterMessageResult, normalize_jid,
};
use rust_wa_core::error::AppError;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use crate::api::middleware::resolve_device;
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct NewsletterDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct NewsletterInfoQuery {
    pub device_id: Option<String>,
    pub newsletter_id: Option<String>,
    pub invite: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct NewsletterMessagesQuery {
    pub device_id: Option<String>,
    pub newsletter_id: String,
    pub count: Option<u32>,
    pub before: Option<u64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct NewsletterFollowRequest {
    pub newsletter_id: String,
}

fn normalize_newsletter_id(raw: &str) -> Result<String, AppError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidRequest(
            "newsletter_id must not be empty".to_string(),
        ));
    }
    if trimmed.contains('@') {
        normalize_jid(trimmed)
    } else {
        Ok(format!("{trimmed}@newsletter"))
    }
}

#[utoipa::path(
    post,
    path = "/newsletter/follow",
    tag = "Newsletter",
    security(("basic_auth" = [])),
    params(
        NewsletterDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = NewsletterFollowRequest,
    responses((status = 200, description = "Followed newsletter", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn follow_newsletter(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NewsletterDeviceQuery>,
    AppJson(req): AppJson<NewsletterFollowRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_newsletter_id(&req.newsletter_id)?;
    client.follow_newsletter(&jid, true).await?;
    Ok(ApiJson::empty("newsletter followed"))
}

#[utoipa::path(
    post,
    path = "/newsletter/unfollow",
    tag = "Newsletter",
    security(("basic_auth" = [])),
    params(
        NewsletterDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = NewsletterFollowRequest,
    responses((status = 200, description = "Unfollowed newsletter", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn unfollow_newsletter(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NewsletterDeviceQuery>,
    AppJson(req): AppJson<NewsletterFollowRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_newsletter_id(&req.newsletter_id)?;
    client.follow_newsletter(&jid, false).await?;
    Ok(ApiJson::empty("newsletter unfollowed"))
}

#[utoipa::path(
    get,
    path = "/newsletter/info",
    tag = "Newsletter",
    security(("basic_auth" = [])),
    params(
        NewsletterInfoQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Newsletter info", body = inline(ApiResponse<NewsletterInfoResult>)))
)]
pub async fn newsletter_info(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NewsletterInfoQuery>,
) -> ApiResult<NewsletterInfoResult> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target = query
        .newsletter_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(normalize_newsletter_id)
        .transpose()?
        .or_else(|| {
            query
                .invite
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
        .ok_or_else(|| {
            ApiErrorResponse(AppError::InvalidRequest(
                "either newsletter_id or invite query parameter is required".to_string(),
            ))
        })?;

    let info = client.newsletter_info(&target).await?;
    Ok(ApiJson::ok("newsletter info fetched", info))
}

#[utoipa::path(
    get,
    path = "/newsletter/messages",
    tag = "Newsletter",
    security(("basic_auth" = [])),
    params(
        NewsletterMessagesQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Newsletter messages", body = inline(ApiResponse<Vec<NewsletterMessageResult>>)))
)]
pub async fn newsletter_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<NewsletterMessagesQuery>,
) -> ApiResult<Vec<NewsletterMessageResult>> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let jid = normalize_newsletter_id(&query.newsletter_id)?;
    let messages = client
        .newsletter_messages(&jid, query.count.unwrap_or(20), query.before)
        .await?;
    Ok(ApiJson::ok("newsletter messages fetched", messages))
}
