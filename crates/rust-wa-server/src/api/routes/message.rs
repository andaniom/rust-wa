use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use bytes::Bytes;
use rust_wa_core::db::messages::{
    MessageRepo, RecordEditParams, UpsertMessageParams, UpsertReactionParams,
};
use rust_wa_core::domain::{
    ApiResponse, DownloadMediaResponse, MediaDownloadRef, MediaKind, MessageForwardRequest,
    MessagePinRequest, MessageReactionRequest, MessageTargetContext, MessageTargetRequest,
    MessageUpdateRequest, SendMediaCmd, SendMessageOutcome, SendTextCmd, UploadedMediaMetadata,
    is_group_jid, normalize_jid,
};
use serde::Deserialize;
use sqlx::SqlitePool;
use utoipa::IntoParams;

use crate::api::middleware::resolve_device;
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult, AppJson};
use crate::state::AppState;

async fn resolve_target_context(
    pool: &SqlitePool,
    device_id: &str,
    chat_jid: &str,
    message_id: &str,
    req_from_me: Option<bool>,
    req_participant: Option<String>,
    default_from_me: bool,
) -> MessageTargetContext {
    let explicit_participant = req_participant
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|p| normalize_jid(&p).unwrap_or(p));

    let stored = if req_from_me.is_none() || explicit_participant.is_none() {
        MessageRepo::get(pool, device_id, message_id, Some(chat_jid))
            .await
            .ok()
    } else {
        None
    };

    let from_me = req_from_me.unwrap_or_else(|| {
        stored
            .as_ref()
            .map(|m| m.is_from_me)
            .unwrap_or(default_from_me)
    });

    let participant = explicit_participant.or_else(|| {
        stored.and_then(|m| (!m.is_from_me && is_group_jid(chat_jid)).then_some(m.sender))
    });

    MessageTargetContext {
        from_me,
        participant,
    }
}

fn default_mime_for_kind(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image/jpeg",
        MediaKind::Video => "video/mp4",
        MediaKind::Audio => "audio/ogg; codecs=opus",
        MediaKind::File => "application/octet-stream",
        MediaKind::Sticker => "image/webp",
    }
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct MessageDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct DownloadMediaQuery {
    pub device_id: Option<String>,
    pub chat_jid: Option<String>,
    pub phone: Option<String>,
    pub raw: Option<bool>,
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/revoke",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message revoked", body = inline(ApiResponse<SendMessageOutcome>)))
)]
pub async fn revoke_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<SendMessageOutcome> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        true,
    )
    .await;
    let outcome = client.revoke_message(&chat_jid, &message_id, ctx).await?;
    let _ = MessageRepo::mark_revoked(&state.pool, &record.device_id, &chat_jid, &message_id).await;
    Ok(ApiJson::ok("message revoked", outcome))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/delete",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message deleted", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn delete_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        true,
    )
    .await;
    client.delete_message(&chat_jid, &message_id, ctx).await?;
    let _ = MessageRepo::delete_message(&state.pool, &record.device_id, &chat_jid, &message_id).await;
    Ok(ApiJson::empty("message deleted"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/reaction",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageReactionRequest,
    responses((status = 200, description = "Reaction sent", body = inline(ApiResponse<SendMessageOutcome>)))
)]
pub async fn react_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageReactionRequest>,
) -> ApiResult<SendMessageOutcome> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        false,
    )
    .await;
    let snap = client.status().await;
    let outcome = client
        .react_message(&chat_jid, &message_id, &req.emoji, ctx)
        .await?;
    let _ = MessageRepo::upsert_reaction(
        &state.pool,
        UpsertReactionParams {
            device_id: record.device_id,
            chat_jid,
            message_id,
            reactor_jid: snap.jid,
            emoji: req.emoji,
            is_from_me: true,
            reaction_timestamp: outcome.timestamp.clone(),
        },
    )
    .await;
    Ok(ApiJson::ok("reaction sent", outcome))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/update",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageUpdateRequest,
    responses((status = 200, description = "Message updated", body = inline(ApiResponse<SendMessageOutcome>)))
)]
pub async fn update_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageUpdateRequest>,
) -> ApiResult<SendMessageOutcome> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let snap = client.status().await;
    let outcome = client
        .update_message(&chat_jid, &message_id, &req.message)
        .await?;
    let _ = MessageRepo::record_edit(
        &state.pool,
        RecordEditParams {
            device_id: record.device_id,
            chat_jid,
            original_message_id: message_id,
            edit_event_id: outcome.message_id.clone(),
            editor: snap.jid,
            new_content: req.message,
            edited_at: outcome.timestamp.clone(),
        },
    )
    .await;
    Ok(ApiJson::ok("message updated", outcome))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/read",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message marked read", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn read_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        false,
    )
    .await;
    client
        .mark_read(&chat_jid, vec![message_id], ctx.participant.as_deref())
        .await?;
    Ok(ApiJson::empty("message marked as read"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/played",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message marked played", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn played_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        false,
    )
    .await;
    client
        .mark_played(&chat_jid, &message_id, ctx.participant.as_deref())
        .await?;
    Ok(ApiJson::empty("message marked as played"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/star",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message starred", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn star_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        true,
    )
    .await;
    client.star_message(&chat_jid, &message_id, true, ctx).await?;
    let _ = MessageRepo::set_starred(&state.pool, &record.device_id, &chat_jid, &message_id, true).await;
    Ok(ApiJson::empty("message starred"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/unstar",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message unstarred", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn unstar_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        true,
    )
    .await;
    client.star_message(&chat_jid, &message_id, false, ctx).await?;
    let _ = MessageRepo::set_starred(&state.pool, &record.device_id, &chat_jid, &message_id, false).await;
    Ok(ApiJson::empty("message unstarred"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/pin",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessagePinRequest,
    responses((status = 200, description = "Message pinned", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn pin_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessagePinRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        true,
    )
    .await;
    client
        .pin_message(&chat_jid, &message_id, true, req.duration, ctx)
        .await?;
    let _ = MessageRepo::set_pinned(&state.pool, &record.device_id, &chat_jid, &message_id, true).await;
    Ok(ApiJson::empty("message pinned"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/unpin",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageTargetRequest,
    responses((status = 200, description = "Message unpinned", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn unpin_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageTargetRequest>,
) -> ApiResult<serde_json::Value> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    let ctx = resolve_target_context(
        &state.pool,
        &record.device_id,
        &chat_jid,
        &message_id,
        req.from_me,
        req.participant,
        true,
    )
    .await;
    client
        .pin_message(&chat_jid, &message_id, false, None, ctx)
        .await?;
    let _ = MessageRepo::set_pinned(&state.pool, &record.device_id, &chat_jid, &message_id, false).await;
    Ok(ApiJson::empty("message unpinned"))
}

#[utoipa::path(
    post,
    path = "/message/{message_id}/forward",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        MessageDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = MessageForwardRequest,
    responses((status = 200, description = "Message forwarded", body = inline(ApiResponse<SendMessageOutcome>)))
)]
pub async fn forward_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<MessageDeviceQuery>,
    AppJson(req): AppJson<MessageForwardRequest>,
) -> ApiResult<SendMessageOutcome> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let source_chat = if req.phone.trim().is_empty() {
        None
    } else {
        Some(normalize_jid(&req.phone)?)
    };
    let target_jid = normalize_jid(&req.target_phone)?;
    let stored = MessageRepo::get(
        &state.pool,
        &record.device_id,
        &message_id,
        source_chat.as_deref(),
    )
    .await?;

    let snap = client.status().await;
    let media_kind = match stored.media_type.as_str() {
        "image" => Some(MediaKind::Image),
        "video" => Some(MediaKind::Video),
        "audio" | "ptt" => Some(MediaKind::Audio),
        "document" | "file" => Some(MediaKind::File),
        "sticker" => Some(MediaKind::Sticker),
        _ => None,
    };

    let outcome = if let Some(kind) = media_kind {
        let is_ptt = stored.media_type == "ptt";
        let can_reuse_upload = !req.force_reupload
            && stored.file_sha256.as_ref().is_some_and(|v| !v.is_empty())
            && stored.media_key.as_ref().is_some_and(|v| !v.is_empty())
            && (!stored.direct_path.is_empty() || !stored.url.is_empty());

        let caption = if stored.content.is_empty() {
            None
        } else {
            Some(stored.content.clone())
        };

        let (data, fname, mime_type, file_len, reused_upload) = if can_reuse_upload {
            let fname = (!stored.filename.is_empty()).then(|| stored.filename.clone());
            let mime = if stored.mime_type.trim().is_empty() {
                default_mime_for_kind(kind).to_string()
            } else {
                stored.mime_type.clone()
            };
            let reused = UploadedMediaMetadata {
                url: stored.url.clone(),
                direct_path: stored.direct_path.clone(),
                media_key: stored.media_key.clone().unwrap_or_default(),
                file_sha256: stored.file_sha256.clone().unwrap_or_default(),
                file_enc_sha256: stored.file_enc_sha256.clone().unwrap_or_default(),
                file_length: stored.file_length,
            };
            (Bytes::new(), fname, mime, stored.file_length, Some(reused))
        } else {
            let dl = client
                .download_media(MediaDownloadRef {
                    message_id: stored.id.clone(),
                    chat_jid: stored.chat_jid.clone(),
                    media_type: stored.media_type.clone(),
                    url: stored.url.clone(),
                    direct_path: stored.direct_path.clone(),
                    media_key: stored.media_key.clone(),
                    file_sha256: stored.file_sha256.clone(),
                    file_enc_sha256: stored.file_enc_sha256.clone(),
                    file_length: stored.file_length.max(0) as u64,
                    mime_type: stored.mime_type.clone(),
                    filename: stored.filename.clone(),
                })
                .await?;

            let file_len = dl.data.len() as i64;
            let fname = if dl.filename.is_empty() {
                None
            } else {
                Some(dl.filename.clone())
            };
            let mime = if dl.mime_type.trim().is_empty() {
                default_mime_for_kind(kind).to_string()
            } else {
                dl.mime_type
            };
            (dl.data, fname, mime, file_len, None)
        };

        let out = client
            .send_media(SendMediaCmd {
                phone: target_jid.clone(),
                kind,
                data,
                filename: fname.clone(),
                mime_type: mime_type.clone(),
                caption,
                reply_message_id: None,
                view_once: false,
                compress: true,
                ptt: is_ptt,
                is_forwarded: true,
                duration_secs: None,
                media_duration_secs: None,
                reused_upload,
                message_id: None,
            })
            .await?;

        let (url, direct_path, media_key, file_sha256, file_enc_sha256, final_len) =
            if let Some(ref m) = out.media {
                (
                    m.url.clone(),
                    m.direct_path.clone(),
                    (!m.media_key.is_empty()).then(|| m.media_key.clone()),
                    (!m.file_sha256.is_empty()).then(|| m.file_sha256.clone()),
                    (!m.file_enc_sha256.is_empty()).then(|| m.file_enc_sha256.clone()),
                    if m.file_length > 0 { m.file_length } else { file_len },
                )
            } else {
                (String::new(), String::new(), None, None, None, file_len)
            };

        let _ = state
            .device_manager
            .record_outgoing_message(
                UpsertMessageParams {
                    id: out.message_id.clone(),
                    chat_jid: out.chat_jid.clone(),
                    device_id: record.device_id,
                    sender: snap.jid,
                    sender_name: snap.push_name,
                    content: stored.content,
                    timestamp: out.timestamp.clone(),
                    is_from_me: true,
                    media_type: stored.media_type,
                    filename: fname.unwrap_or_default(),
                    mime_type,
                    url,
                    direct_path,
                    media_key,
                    file_sha256,
                    file_enc_sha256,
                    file_length: final_len,
                    context_metadata: String::new(),
                },
                None,
            )
            .await;
        out
    } else {
        let text = if stored.content.is_empty() {
            format!("[{}]", stored.media_type)
        } else {
            stored.content
        };
        let out = client
            .send_text(SendTextCmd {
                phone: target_jid,
                message: text.clone(),
                reply_message_id: None,
                mentions: Vec::new(),
                is_forwarded: true,
                duration_secs: None,
                message_id: None,
            })
            .await?;

        let _ = state
            .device_manager
            .record_outgoing_message(
                UpsertMessageParams {
                    id: out.message_id.clone(),
                    chat_jid: out.chat_jid.clone(),
                    device_id: record.device_id,
                    sender: snap.jid,
                    sender_name: snap.push_name,
                    content: text,
                    timestamp: out.timestamp.clone(),
                    is_from_me: true,
                    media_type: String::new(),
                    filename: String::new(),
                    mime_type: String::new(),
                    url: String::new(),
                    direct_path: String::new(),
                    media_key: None,
                    file_sha256: None,
                    file_enc_sha256: None,
                    file_length: 0,
                    context_metadata: String::new(),
                },
                None,
            )
            .await;
        out
    };

    state.metrics.inc_message_sent();
    Ok(ApiJson::ok("message forwarded", outcome))
}

#[utoipa::path(
    get,
    path = "/message/{message_id}/download",
    tag = "Message",
    security(("basic_auth" = [])),
    params(
        ("message_id" = String, Path, description = "Message ID"),
        DownloadMediaQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Downloaded media (JSON base64 or raw binary when ?raw=true)", body = inline(ApiResponse<DownloadMediaResponse>))
    )
)]
pub async fn download_media(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(message_id): Path<String>,
    Query(query): Query<DownloadMediaQuery>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = match (
        query.chat_jid.as_deref().map(str::trim).filter(|s| !s.is_empty()),
        query.phone.as_deref().map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(cj), _) => Some(normalize_jid(cj)?),
        (None, Some(phone)) => Some(normalize_jid(phone)?),
        (None, None) => None,
    };

    let stored = MessageRepo::get(
        &state.pool,
        &record.device_id,
        &message_id,
        chat_jid.as_deref(),
    )
    .await?;

    let dl = client
        .download_media(MediaDownloadRef {
            message_id: stored.id.clone(),
            chat_jid: stored.chat_jid.clone(),
            media_type: stored.media_type.clone(),
            url: stored.url,
            direct_path: stored.direct_path,
            media_key: stored.media_key,
            file_sha256: stored.file_sha256,
            file_enc_sha256: stored.file_enc_sha256,
            file_length: stored.file_length.max(0) as u64,
            mime_type: stored.mime_type,
            filename: stored.filename,
        })
        .await?;

    state.metrics.inc_media_download();

    if query.raw == Some(true) {
        let safe_name: String = dl
            .filename
            .chars()
            .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n' | '/' | '\0'))
            .collect();
        let filename = if safe_name.is_empty() {
            format!("{message_id}.bin")
        } else {
            safe_name
        };
        let mime = if dl.mime_type.trim().is_empty() {
            "application/octet-stream".to_string()
        } else {
            dl.mime_type
        };

        let mut resp = Response::new(Body::from(dl.data));
        *resp.status_mut() = StatusCode::OK;
        if let Ok(ct) = HeaderValue::from_str(&mime) {
            resp.headers_mut().insert(header::CONTENT_TYPE, ct);
        }
        if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{filename}\"")) {
            resp.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
        }
        return Ok(resp);
    }

    let encoded = base64::engine::general_purpose::STANDARD.encode(&dl.data);
    let payload = DownloadMediaResponse {
        message_id: stored.id,
        chat_jid: stored.chat_jid,
        media_type: if dl.media_type.is_empty() {
            stored.media_type
        } else {
            dl.media_type
        },
        mime_type: dl.mime_type,
        filename: dl.filename,
        file_length: dl.data.len(),
        data_base64: encoded,
    };

    Ok(ApiJson::ok("media downloaded", payload).into_response())
}
