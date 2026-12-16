use axum::extract::{Multipart, Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use base64::Engine;
use chrono::SecondsFormat;
use rust_wa_core::db::blasts::BlastRepo;
use rust_wa_core::db::pool::now_rfc3339;
use rust_wa_core::domain::{
    ApiResponse, BlastListFilter, BlastMessageType, BlastPreviewResult, BlastRecipientRecord,
    BlastRecord, CreateBlastInput, Paginated, sha256_hex,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_workers::{
    BlastAsset, compute_device_sender_ref, device_account_key, parse_and_render_blast_csv,
    parse_scheduled_at_utc, verify_sender_ref,
};
use serde::Deserialize;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api::middleware::{
    IdempotencyCheck, check_idempotency, extract_idempotency_key, finish_idempotency_ok,
    release_idempotency_on_err, resolve_device,
};
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct BlastDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct BlastListQuery {
    pub device_id: Option<String>,
    pub status: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

#[derive(Debug, ToSchema)]
#[allow(dead_code)]
pub struct BlastPreviewMultipartSchema {
    #[schema(value_type = Option<String>, format = Binary)]
    pub recipients_csv: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub csv: Option<String>,
    pub name: Option<String>,
    pub message_type: String,
    pub template: String,
    #[schema(value_type = Option<String>, format = Binary)]
    pub image: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub video: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub file: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub document: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub media: Option<String>,
    pub media_url: Option<String>,
    pub image_url: Option<String>,
    pub video_url: Option<String>,
    pub file_url: Option<String>,
    pub content_base64: Option<String>,
    pub data_base64: Option<String>,
}

#[derive(Debug, ToSchema)]
#[allow(dead_code)]
pub struct CreateBlastMultipartSchema {
    #[schema(value_type = Option<String>, format = Binary)]
    pub recipients_csv: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub csv: Option<String>,
    pub name: String,
    pub message_type: String,
    pub template: String,
    pub interval_seconds: i64,
    pub sender_ref: String,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub image: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub video: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub file: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub document: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub media: Option<String>,
    pub media_url: Option<String>,
    pub image_url: Option<String>,
    pub video_url: Option<String>,
    pub file_url: Option<String>,
    pub content_base64: Option<String>,
    pub data_base64: Option<String>,
}

#[derive(Default)]
struct BlastMultipartFields {
    recipients_csv: Option<Vec<u8>>,
    name: Option<String>,
    message_type: Option<String>,
    template: Option<String>,
    interval_seconds: Option<i64>,
    sender_ref: Option<String>,
    scheduled_at: Option<String>,
    timezone: Option<String>,
    media_bytes: Option<Vec<u8>>,
    media_filename: Option<String>,
    media_mime_type: Option<String>,
    media_url: Option<String>,
    content_base64: Option<String>,
}

async fn parse_blast_multipart(
    mut multipart: Multipart,
    max_file_size: usize,
) -> Result<BlastMultipartFields, ApiErrorResponse> {
    let mut out = BlastMultipartFields::default();

    while let Some(field) = multipart.next_field().await? {
        let name = field.name().unwrap_or("").to_string();
        match name.as_str() {
            "recipients_csv" | "csv" => {
                let bytes = field.bytes().await?;
                if bytes.len() > max_file_size {
                    return Err(ApiErrorResponse(AppError::PayloadTooLarge(format!(
                        "recipients_csv exceeds max_file_size ({max_file_size} bytes)"
                    ))));
                }
                out.recipients_csv = Some(bytes.to_vec());
            }
            "image" | "video" | "file" | "document" | "media" => {
                let filename = field.file_name().map(ToString::to_string);
                let content_type = field.content_type().map(ToString::to_string);
                let bytes = field.bytes().await?;
                if bytes.len() > max_file_size {
                    return Err(ApiErrorResponse(AppError::PayloadTooLarge(format!(
                        "media attachment exceeds max_file_size ({max_file_size} bytes)"
                    ))));
                }
                if !bytes.is_empty() {
                    out.media_bytes = Some(bytes.to_vec());
                    out.media_filename = filename;
                    out.media_mime_type = content_type;
                }
            }
            "name" => out.name = Some(field.text().await?),
            "message_type" => out.message_type = Some(field.text().await?),
            "template" => out.template = Some(field.text().await?),
            "interval_seconds" => {
                let txt = field.text().await?;
                let val = txt.trim().parse::<i64>().map_err(|_| {
                    AppError::InvalidRequest("interval_seconds must be an integer".to_string())
                })?;
                out.interval_seconds = Some(val);
            }
            "sender_ref" => out.sender_ref = Some(field.text().await?),
            "scheduled_at" => out.scheduled_at = Some(field.text().await?),
            "timezone" => out.timezone = Some(field.text().await?),
            "media_url" | "image_url" | "video_url" | "file_url" => {
                out.media_url = Some(field.text().await?)
            }
            "content_base64" | "data_base64" => out.content_base64 = Some(field.text().await?),
            _ => {}
        }
    }

    Ok(out)
}

#[utoipa::path(
    post,
    path = "/send/blasts/preview",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        BlastDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body(content = BlastPreviewMultipartSchema, content_type = "multipart/form-data"),
    responses(
        (status = 200, description = "CSV preview and recipient deduplication summary", body = inline(ApiResponse<BlastPreviewResult>))
    )
)]
pub async fn preview_blast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BlastDeviceQuery>,
    multipart: Multipart,
) -> ApiResult<BlastPreviewResult> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let fields = parse_blast_multipart(multipart, state.config.max_file_size).await?;

    let csv_bytes = fields.recipients_csv.ok_or_else(|| {
        AppError::InvalidRequest("recipients_csv file is required".to_string())
    })?;
    let template = fields.template.unwrap_or_default();
    let msg_type_raw = fields
        .message_type
        .as_deref()
        .unwrap_or("text")
        .trim()
        .to_string();
    let _msg_type = BlastMessageType::parse(&msg_type_raw).ok_or_else(|| {
        AppError::InvalidRequest(format!("unsupported blast message_type '{msg_type_raw}'"))
    })?;

    let parsed = parse_and_render_blast_csv(&csv_bytes, &template)?;
    let snap = client.status().await;
    let live_jid = if snap.jid.is_empty() {
        record.jid.as_str()
    } else {
        snap.jid.as_str()
    };
    let sender_ref = compute_device_sender_ref(&record, Some(live_jid));

    Ok(ApiJson::ok(
        "blast preview generated",
        BlastPreviewResult {
            total_recipients: parsed.total_recipients,
            skipped_duplicates: parsed.skipped_duplicates,
            preview: parsed.preview_rows,
            sender_ref,
        },
    ))
}

#[utoipa::path(
    post,
    path = "/send/blasts",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        BlastDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body(content = CreateBlastMultipartSchema, content_type = "multipart/form-data"),
    responses(
        (status = 200, description = "Created blast campaign", body = inline(ApiResponse<BlastRecord>))
    )
)]
pub async fn create_blast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BlastDeviceQuery>,
    multipart: Multipart,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let fields = parse_blast_multipart(multipart, state.config.max_file_size).await?;

    let csv_bytes = fields.recipients_csv.ok_or_else(|| {
        AppError::InvalidRequest("recipients_csv file is required".to_string())
    })?;
    let name = fields
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Untitled Blast")
        .to_string();
    let msg_type_raw = fields
        .message_type
        .as_deref()
        .unwrap_or("text")
        .trim()
        .to_string();
    let message_type = BlastMessageType::parse(&msg_type_raw).ok_or_else(|| {
        AppError::InvalidRequest(format!("unsupported blast message_type '{msg_type_raw}'"))
    })?;
    let template = fields.template.unwrap_or_default();
    let interval_seconds = fields.interval_seconds.unwrap_or(5);
    if !(2..=60).contains(&interval_seconds) {
        return Err(ApiErrorResponse(AppError::InvalidRequest(
            "interval_seconds must be between 2 and 60".to_string(),
        )));
    }

    let snap = client.status().await;
    let live_jid = if snap.jid.is_empty() {
        record.jid.as_str()
    } else {
        snap.jid.as_str()
    };
    let expected_sender_ref = compute_device_sender_ref(&record, Some(live_jid));
    let provided_sender_ref = fields.sender_ref.unwrap_or_default();
    verify_sender_ref(&expected_sender_ref, &provided_sender_ref)?;

    let asset_json = match message_type {
        BlastMessageType::Text => String::new(),
        BlastMessageType::Image | BlastMessageType::Video | BlastMessageType::File => {
            if let Some(url) = fields
                .media_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let _ = validate_outbound_url(url, state.config.allow_private_urls).await?;
                serde_json::to_string(&BlastAsset {
                    data_base64: None,
                    media_url: Some(url.to_string()),
                    mime_type: fields.media_mime_type.unwrap_or_default(),
                    filename: fields.media_filename,
                })?
            } else if let Some(b64) = fields
                .content_base64
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(stripped)
                    .map_err(|e| AppError::InvalidRequest(format!("invalid base64 media: {e}")))?;
                if decoded.len() > state.config.max_file_size {
                    return Err(ApiErrorResponse(AppError::PayloadTooLarge(format!(
                        "media exceeds max_file_size ({} bytes)",
                        state.config.max_file_size
                    ))));
                }
                serde_json::to_string(&BlastAsset {
                    data_base64: Some(stripped.to_string()),
                    media_url: None,
                    mime_type: fields.media_mime_type.unwrap_or_default(),
                    filename: fields.media_filename,
                })?
            } else if let Some(bytes) = fields.media_bytes {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
                serde_json::to_string(&BlastAsset {
                    data_base64: Some(encoded),
                    media_url: None,
                    mime_type: fields.media_mime_type.unwrap_or_default(),
                    filename: fields.media_filename,
                })?
            } else {
                return Err(ApiErrorResponse(AppError::InvalidRequest(format!(
                    "media attachment is required for message_type '{}'",
                    message_type.as_str()
                ))));
            }
        }
    };

    let explicit_scheduled_at = match fields
        .scheduled_at
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            let tz = fields.timezone.as_deref().unwrap_or("UTC");
            Some(parse_scheduled_at_utc(raw, tz)?.to_rfc3339_opts(SecondsFormat::Secs, true))
        }
        None => None,
    };

    let mut hash_buf = Vec::new();
    hash_buf.extend_from_slice(name.as_bytes());
    hash_buf.push(0);
    hash_buf.extend_from_slice(message_type.as_str().as_bytes());
    hash_buf.push(0);
    hash_buf.extend_from_slice(template.as_bytes());
    hash_buf.push(0);
    hash_buf.extend_from_slice(interval_seconds.to_string().as_bytes());
    hash_buf.push(0);
    hash_buf.extend_from_slice(explicit_scheduled_at.as_deref().unwrap_or("").as_bytes());
    hash_buf.push(0);
    hash_buf.extend_from_slice(asset_json.as_bytes());
    hash_buf.push(0);
    hash_buf.extend_from_slice(&csv_bytes);
    let request_hash = sha256_hex(&hash_buf);

    let active_idemp =
        match check_idempotency(&state, "blast", &record.device_id, &headers, &hash_buf).await? {
            IdempotencyCheck::Proceed(active) => active,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };

    let scheduled_at = explicit_scheduled_at.unwrap_or_else(now_rfc3339);

    let idempotency_key = extract_idempotency_key(&headers);
    let parsed = match parse_and_render_blast_csv(&csv_bytes, &template) {
        Ok(p) => p,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            return Err(ApiErrorResponse(err));
        }
    };

    let account = device_account_key(&record.device_id, live_jid);
    let created = match BlastRepo::create(
        &state.pool,
        CreateBlastInput {
            id: Uuid::new_v4().to_string(),
            device_id: record.device_id.clone(),
            account,
            name,
            message_type,
            asset_json,
            request_hash,
            interval_seconds,
            scheduled_at,
            idempotency_key,
            recipients: parsed.recipients,
        },
    )
    .await
    {
        Ok(b) => b,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            return Err(ApiErrorResponse(err));
        }
    };

    finish_idempotency_ok(&state, active_idemp, "blast campaign created", created).await
}

#[utoipa::path(
    get,
    path = "/send/blasts",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        BlastListQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Paginated blast campaigns", body = inline(ApiResponse<Paginated<BlastRecord>>))
    )
)]
pub async fn list_blasts(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<BlastListQuery>,
) -> ApiResult<Paginated<BlastRecord>> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let filter = BlastListFilter {
        status: query.status,
        limit: query.limit,
        offset: query.offset,
    };
    let page = BlastRepo::list(&state.pool, &record.device_id, &filter).await?;
    Ok(ApiJson::ok("blasts listed", page))
}

#[utoipa::path(
    get,
    path = "/send/blasts/{id}",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        ("id" = String, Path, description = "Blast ID"),
        BlastDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Blast campaign summary", body = inline(ApiResponse<BlastRecord>))
    )
)]
pub async fn get_blast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<BlastDeviceQuery>,
) -> ApiResult<BlastRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let blast = BlastRepo::get(&state.pool, &record.device_id, &id).await?;
    Ok(ApiJson::ok("blast summary", blast))
}

#[utoipa::path(
    get,
    path = "/send/blasts/{id}/recipients",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        ("id" = String, Path, description = "Blast ID"),
        BlastListQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Paginated blast recipients", body = inline(ApiResponse<Paginated<BlastRecipientRecord>>))
    )
)]
pub async fn list_blast_recipients(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<BlastListQuery>,
) -> ApiResult<Paginated<BlastRecipientRecord>> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let filter = BlastListFilter {
        status: query.status,
        limit: query.limit,
        offset: query.offset,
    };
    let page = BlastRepo::list_recipients(&state.pool, &record.device_id, &id, &filter).await?;
    Ok(ApiJson::ok("blast recipients listed", page))
}

#[utoipa::path(
    post,
    path = "/send/blasts/{id}/pause",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        ("id" = String, Path, description = "Blast ID"),
        BlastDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Paused blast campaign", body = inline(ApiResponse<BlastRecord>))
    )
)]
pub async fn pause_blast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<BlastDeviceQuery>,
) -> ApiResult<BlastRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let blast = state.blast_worker.pause(&record.device_id, &id).await?;
    Ok(ApiJson::ok("blast paused", blast))
}

#[utoipa::path(
    post,
    path = "/send/blasts/{id}/resume",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        ("id" = String, Path, description = "Blast ID"),
        BlastDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Resumed blast campaign", body = inline(ApiResponse<BlastRecord>))
    )
)]
pub async fn resume_blast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<BlastDeviceQuery>,
) -> ApiResult<BlastRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let blast = state.blast_worker.resume(&record.device_id, &id).await?;
    Ok(ApiJson::ok("blast resumed", blast))
}

#[utoipa::path(
    post,
    path = "/send/blasts/{id}/cancel",
    tag = "Blasts",
    security(("basic_auth" = [])),
    params(
        ("id" = String, Path, description = "Blast ID"),
        BlastDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    responses(
        (status = 200, description = "Cancelled blast campaign", body = inline(ApiResponse<BlastRecord>))
    )
)]
pub async fn cancel_blast(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Query(query): Query<BlastDeviceQuery>,
) -> ApiResult<BlastRecord> {
    let (record, _) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let blast = state.blast_worker.cancel(&record.device_id, &id).await?;
    Ok(ApiJson::ok("blast cancelled", blast))
}
