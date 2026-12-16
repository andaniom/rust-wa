use std::collections::BTreeMap;

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use rust_wa_core::db::chats::ChatRepo;
use rust_wa_core::db::messages::MessageRepo;
use rust_wa_core::domain::{
    ApiResponse, ChatListFilter, ChatMessagesFilter, ChatRecord, MessageDetail, Paginated,
    is_group_jid, normalize_jid,
};
use rust_wa_core::error::AppError;
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};

use crate::api::middleware::resolve_device;
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ChatListQuery {
    pub device_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub search: Option<String>,
    pub has_media: Option<bool>,
    pub archived: Option<bool>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ChatMessagesQuery {
    pub device_id: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub media_only: Option<bool>,
    pub is_from_me: Option<bool>,
    pub search: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct ChatDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, ToSchema)]
pub struct ChatHistoryRequest {
    pub oldest_message_id: Option<String>,
    pub oldest_from_me: Option<bool>,
    pub count: Option<u32>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChatPinRequest {
    pub pinned: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChatDisappearingRequest {
    pub timer_seconds: u32,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChatArchiveRequest {
    pub archived: bool,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChatReadRequest {
    pub read: bool,
}

#[utoipa::path(
    get,
    path = "/chats",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ChatListQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Paginated chat list", body = inline(ApiResponse<Paginated<ChatRecord>>)))
)]
pub async fn list_chats(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<ChatListQuery>,
) -> ApiResult<Paginated<ChatRecord>> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let filter = ChatListFilter {
        limit: query.limit,
        offset: query.offset,
        search: query.search,
        has_media: query.has_media,
        archived: query.archived,
    };
    let page = ChatRepo::list(&state.pool, &record.device_id, &filter).await?;
    Ok(ApiJson::ok("chats listed", page))
}

#[utoipa::path(
    get,
    path = "/chat/{chat_jid}/messages",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ("chat_jid" = String, Path, description = "Chat JID or phone"),
        ChatMessagesQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses((status = 200, description = "Paginated chat messages", body = inline(ApiResponse<Paginated<MessageDetail>>)))
)]
pub async fn list_chat_messages(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(chat_jid): Path<String>,
    Query(query): Query<ChatMessagesQuery>,
) -> ApiResult<Paginated<MessageDetail>> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let normalized = normalize_jid(&chat_jid)?;
    let filter = ChatMessagesFilter {
        limit: query.limit,
        offset: query.offset,
        start_time: query.start_time,
        end_time: query.end_time,
        media_only: query.media_only,
        is_from_me: query.is_from_me,
        search: query.search,
    };
    let page = MessageRepo::list_for_chat(&state.pool, &record.device_id, &normalized, &filter).await?;
    Ok(ApiJson::ok("chat messages listed", page))
}

#[utoipa::path(
    post,
    path = "/chat/{chat_jid}/history",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ("chat_jid" = String, Path, description = "Chat JID"),
        ChatDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body(content = Option<ChatHistoryRequest>, description = "Optional history backfill cursor"),
    responses((status = 200, description = "History sync requested", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn request_chat_history(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(chat_jid): Path<String>,
    Query(query): Query<ChatDeviceQuery>,
    body: Option<AppJson<ChatHistoryRequest>>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let normalized = normalize_jid(&chat_jid)?;
    let req = body.map(|AppJson(b)| b).unwrap_or_default();
    client
        .request_chat_history(
            &normalized,
            req.oldest_message_id.as_deref().unwrap_or(""),
            req.oldest_from_me.unwrap_or(false),
            req.count.unwrap_or(50),
        )
        .await?;
    Ok(ApiJson::empty("history sync requested"))
}

#[utoipa::path(
    post,
    path = "/chat/{chat_jid}/pin",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ("chat_jid" = String, Path, description = "Chat JID"),
        ChatDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = ChatPinRequest,
    responses((status = 200, description = "Chat pin updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn pin_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(chat_jid): Path<String>,
    Query(query): Query<ChatDeviceQuery>,
    AppJson(req): AppJson<ChatPinRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let normalized = normalize_jid(&chat_jid)?;
    client.set_chat_pin(&normalized, req.pinned).await?;
    ChatRepo::set_pinned(&state.pool, &record.device_id, &normalized, req.pinned).await?;
    Ok(ApiJson::empty("chat pin updated"))
}

#[utoipa::path(
    post,
    path = "/chat/{chat_jid}/disappearing",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ("chat_jid" = String, Path, description = "Chat JID"),
        ChatDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = ChatDisappearingRequest,
    responses((status = 200, description = "Chat disappearing timer updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn set_chat_disappearing(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(chat_jid): Path<String>,
    Query(query): Query<ChatDeviceQuery>,
    AppJson(req): AppJson<ChatDisappearingRequest>,
) -> ApiResult<serde_json::Value> {
    if !matches!(req.timer_seconds, 0 | 86400 | 604800 | 7776000) {
        return Err(ApiErrorResponse(AppError::InvalidRequest(
            "timer_seconds must be one of 0, 86400, 604800, 7776000".to_string(),
        )));
    }
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let normalized = normalize_jid(&chat_jid)?;
    client
        .set_chat_disappearing(&normalized, req.timer_seconds)
        .await?;
    ChatRepo::set_ephemeral_expiration(
        &state.pool,
        &record.device_id,
        &normalized,
        req.timer_seconds,
    )
    .await?;
    Ok(ApiJson::empty("chat disappearing timer updated"))
}

#[utoipa::path(
    post,
    path = "/chat/{chat_jid}/archive",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ("chat_jid" = String, Path, description = "Chat JID"),
        ChatDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = ChatArchiveRequest,
    responses((status = 200, description = "Chat archive status updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn archive_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(chat_jid): Path<String>,
    Query(query): Query<ChatDeviceQuery>,
    AppJson(req): AppJson<ChatArchiveRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let normalized = normalize_jid(&chat_jid)?;
    client.set_chat_archive(&normalized, req.archived).await?;
    ChatRepo::set_archived(&state.pool, &record.device_id, &normalized, req.archived).await?;
    Ok(ApiJson::empty("chat archive updated"))
}

#[utoipa::path(
    post,
    path = "/chat/{chat_jid}/read",
    tag = "Chat",
    security(("basic_auth" = [])),
    params(
        ("chat_jid" = String, Path, description = "Chat JID"),
        ChatDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = ChatReadRequest,
    responses((status = 200, description = "Chat read status updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn read_chat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(chat_jid): Path<String>,
    Query(query): Query<ChatDeviceQuery>,
    AppJson(req): AppJson<ChatReadRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let normalized = normalize_jid(&chat_jid)?;
    client.set_chat_read(&normalized, req.read).await?;
    if req.read {
        let msgs = MessageRepo::list_for_chat(
            &state.pool,
            &record.device_id,
            &normalized,
            &ChatMessagesFilter {
                limit: Some(20),
                is_from_me: Some(false),
                ..Default::default()
            },
        )
        .await?;
        if is_group_jid(&normalized) {
            let mut by_sender: BTreeMap<String, Vec<String>> = BTreeMap::new();
            for m in msgs.data {
                by_sender.entry(m.sender).or_default().push(m.id);
            }
            for (sender, ids) in by_sender {
                if !ids.is_empty() {
                    let participant = (!sender.trim().is_empty()).then_some(sender.as_str());
                    client.mark_read(&normalized, ids, participant).await?;
                }
            }
        } else {
            let ids: Vec<String> = msgs.data.into_iter().map(|m| m.id).collect();
            if !ids.is_empty() {
                client.mark_read(&normalized, ids, None).await?;
            }
        }
        ChatRepo::set_unread_count(&state.pool, &record.device_id, &normalized, 0).await?;
    } else {
        ChatRepo::set_unread_count(&state.pool, &record.device_id, &normalized, 1).await?;
    }
    Ok(ApiJson::empty("chat read status updated"))
}
