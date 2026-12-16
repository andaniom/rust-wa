use axum::body::Body;
use axum::extract::{Multipart, Query, Request, State};
use axum::http::{HeaderMap, header};
use axum::response::Response;
use base64::Engine;
use bytes::Bytes;
use chrono::{Datelike, SecondsFormat};
use rust_wa_core::db::messages::UpsertMessageParams;
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::domain::{
    ApiResponse, CreateScheduleInput, InteractiveButton, InteractiveCard, MediaKind,
    ScheduleRecurrence, SendChatPresenceRequest, SendContactCmd, SendInteractiveCmd, SendLinkCmd,
    SendLocationCmd, SendMediaCmd, SendMessageOutcome, SendPollCmd, SendPresenceRequest,
    SendTextCmd, SendTextRequest, normalize_jid, sha256_hex,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_workers::{
    ScheduledMediaPayload, ScheduledTextPayload, device_account_key, parse_scheduled_at_utc,
    parse_timezone,
};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::api::middleware::{
    IdempotencyCheck, check_idempotency, extract_idempotency_key, fetch_remote_media,
    finish_idempotency_ok, release_idempotency_on_err, resolve_device,
};
use crate::api::response::{ApiErrorResponse, ApiJson, ApiResult, AppJson};
use crate::state::AppState;

#[derive(Debug, Default, Deserialize, IntoParams)]
pub struct SendDeviceQuery {
    pub device_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendOutcomeResponse {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    pub status: String,
    pub chat_jid: String,
    pub timestamp: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<String>,
}

impl From<SendMessageOutcome> for SendOutcomeResponse {
    fn from(o: SendMessageOutcome) -> Self {
        Self {
            message_id: Some(o.message_id),
            status: o.status,
            chat_jid: o.chat_jid,
            timestamp: o.timestamp,
            schedule_id: None,
            next_run_at: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SendMediaJsonRequest {
    pub phone: String,
    pub caption: Option<String>,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub reply_message_id: Option<String>,
    #[serde(default)]
    pub view_once: bool,
    #[serde(default = "default_true")]
    pub compress: bool,
    #[serde(default)]
    pub ptt: bool,
    #[serde(default)]
    pub is_forwarded: bool,
    pub duration: Option<u32>,
    #[serde(default)]
    pub media_duration: Option<u32>,
    pub image_url: Option<String>,
    pub video_url: Option<String>,
    pub audio_url: Option<String>,
    pub file_url: Option<String>,
    pub sticker_url: Option<String>,
    pub media_url: Option<String>,
    pub content_base64: Option<String>,
    pub data_base64: Option<String>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, ToSchema)]
#[allow(dead_code)]
pub struct SendMediaMultipartSchema {
    pub phone: String,
    #[schema(value_type = Option<String>, format = Binary)]
    pub image: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub video: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub audio: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub file: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub document: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub media: Option<String>,
    #[schema(value_type = Option<String>, format = Binary)]
    pub sticker: Option<String>,
    pub caption: Option<String>,
    pub filename: Option<String>,
    pub mime_type: Option<String>,
    pub reply_message_id: Option<String>,
    pub view_once: Option<bool>,
    pub compress: Option<bool>,
    pub ptt: Option<bool>,
    pub is_forwarded: Option<bool>,
    pub duration: Option<u32>,
    pub media_duration: Option<u32>,
    pub image_url: Option<String>,
    pub video_url: Option<String>,
    pub audio_url: Option<String>,
    pub file_url: Option<String>,
    pub sticker_url: Option<String>,
    pub media_url: Option<String>,
    pub content_base64: Option<String>,
    pub data_base64: Option<String>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    pub weekdays: Option<Vec<u32>>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendContactRequest {
    pub phone: String,
    pub contact_name: String,
    pub contact_phone: String,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendLinkRequest {
    pub phone: String,
    pub link: String,
    pub caption: Option<String>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendLocationRequest {
    pub phone: String,
    pub latitude: f64,
    pub longitude: f64,
    pub name: Option<String>,
    pub address: Option<String>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendPollRequest {
    pub phone: String,
    pub question: String,
    pub options: Vec<String>,
    pub max_answer: Option<u32>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SendInteractiveRequest {
    pub phone: String,
    pub body: String,
    pub footer: Option<String>,
    #[serde(default)]
    pub buttons: Vec<InteractiveButton>,
    #[serde(default)]
    pub cards: Vec<InteractiveCard>,
    pub scheduled_at: Option<String>,
    pub timezone: Option<String>,
    pub recurrence: Option<String>,
    #[serde(default)]
    pub weekdays: Vec<u32>,
    pub day_of_month: Option<u32>,
    pub end_at: Option<String>,
    pub occurrence_limit: Option<u32>,
}

#[derive(Debug, Clone, Default)]
struct ScheduleOpts<'a> {
    scheduled_at: Option<&'a str>,
    timezone: Option<&'a str>,
    recurrence: Option<&'a str>,
    weekdays: &'a [u32],
    day_of_month: Option<u32>,
    end_at: Option<&'a str>,
    occurrence_limit: Option<u32>,
}

#[allow(clippy::too_many_arguments)]
async fn create_schedule_for_send(
    state: &AppState,
    device_id: &str,
    live_jid: &str,
    recipient: &str,
    message_type: &str,
    payload_json: String,
    opts: ScheduleOpts<'_>,
    idempotency_key: Option<String>,
) -> Result<SendOutcomeResponse, AppError> {
    let raw_sched = opts
        .scheduled_at
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| AppError::InvalidRequest("scheduled_at is required".to_string()))?;
    let tz_str = opts
        .timezone
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("UTC");
    let tz = parse_timezone(tz_str)?;

    let next_run_dt = parse_scheduled_at_utc(raw_sched, tz_str)?;
    let next_run_str = next_run_dt.to_rfc3339_opts(SecondsFormat::Secs, true);

    let rec_str = opts
        .recurrence
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("once");
    let recurrence = ScheduleRecurrence::parse(rec_str).ok_or_else(|| {
        AppError::InvalidRequest(format!("unsupported recurrence '{rec_str}'"))
    })?;

    let day_of_month = if recurrence == ScheduleRecurrence::Monthly {
        opts.day_of_month
            .map(i64::from)
            .or_else(|| Some(i64::from(next_run_dt.with_timezone(&tz).date_naive().day())))
    } else {
        opts.day_of_month.map(i64::from)
    };

    let end_at = opts
        .end_at
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| parse_scheduled_at_utc(s, tz_str))
        .transpose()?
        .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true));

    let weekdays_json = serde_json::to_string(opts.weekdays)?;
    let account = device_account_key(device_id, live_jid);
    let record = ScheduleRepo::create(
        &state.pool,
        CreateScheduleInput {
            id: Uuid::new_v4().to_string(),
            device_id: device_id.to_string(),
            account,
            recipient: recipient.to_string(),
            message_type: message_type.to_string(),
            payload_json,
            scheduled_at: raw_sched.to_string(),
            timezone: tz_str.to_string(),
            recurrence,
            weekdays_json,
            day_of_month,
            end_at,
            occurrence_limit: opts.occurrence_limit.map(i64::from),
            next_run_at: next_run_str.clone(),
            idempotency_key,
        },
    )
    .await?;

    Ok(SendOutcomeResponse {
        message_id: None,
        status: "scheduled".to_string(),
        chat_jid: recipient.to_string(),
        timestamp: next_run_str,
        schedule_id: Some(record.id),
        next_run_at: Some(record.next_run_at),
    })
}

struct PersistSentParams<'a> {
    device_id: &'a str,
    own_jid: &'a str,
    own_push_name: &'a str,
    outcome: &'a SendMessageOutcome,
    content: String,
    media_type: &'a str,
    filename: &'a str,
    mime_type: &'a str,
    file_length: i64,
    context_metadata: String,
}

async fn persist_sent_message(state: &AppState, params: PersistSentParams<'_>) {
    let (url, direct_path, media_key, file_sha256, file_enc_sha256, file_length) =
        if let Some(ref m) = params.outcome.media {
            (
                m.url.clone(),
                m.direct_path.clone(),
                (!m.media_key.is_empty()).then(|| m.media_key.clone()),
                (!m.file_sha256.is_empty()).then(|| m.file_sha256.clone()),
                (!m.file_enc_sha256.is_empty()).then(|| m.file_enc_sha256.clone()),
                if m.file_length > 0 {
                    m.file_length
                } else {
                    params.file_length
                },
            )
        } else {
            (
                String::new(),
                String::new(),
                None,
                None,
                None,
                params.file_length,
            )
        };

    let _ = state
        .device_manager
        .record_outgoing_message(
            UpsertMessageParams {
                id: params.outcome.message_id.clone(),
                chat_jid: params.outcome.chat_jid.clone(),
                device_id: params.device_id.to_string(),
                sender: params.own_jid.to_string(),
                sender_name: params.own_push_name.to_string(),
                content: params.content,
                timestamp: params.outcome.timestamp.clone(),
                is_from_me: true,
                media_type: params.media_type.to_string(),
                filename: params.filename.to_string(),
                mime_type: params.mime_type.to_string(),
                url,
                direct_path,
                media_key,
                file_sha256,
                file_enc_sha256,
                file_length,
                context_metadata: params.context_metadata,
            },
            None,
        )
        .await;
    state.metrics.inc_message_sent();
}

#[utoipa::path(
    post,
    path = "/send/message",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body = SendTextRequest,
    responses(
        (status = 200, description = "Message sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>))
    )
)]
pub async fn send_message(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendTextRequest>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target_bytes = serde_json::to_vec(&req)?;
    let active_idemp =
        match check_idempotency(&state, "send", &record.device_id, &headers, &target_bytes).await? {
            IdempotencyCheck::Proceed(a) => a,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&req.phone)?;
        let snap = client.status().await;

        if req
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            let payload_json = serde_json::to_string(&ScheduledTextPayload {
                message: req.message.clone(),
                reply_message_id: req.reply_message_id.clone(),
                mentions: req.mentions.clone(),
                is_forwarded: req.is_forwarded,
                duration: req.duration,
            })?;
            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                "text",
                payload_json,
                ScheduleOpts {
                    scheduled_at: req.scheduled_at.as_deref(),
                    timezone: req.timezone.as_deref(),
                    recurrence: req.recurrence.as_deref(),
                    weekdays: &req.weekdays,
                    day_of_month: req.day_of_month,
                    end_at: req.end_at.as_deref(),
                    occurrence_limit: req.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let outcome = client
            .send_text(SendTextCmd {
                phone: recipient,
                message: req.message.clone(),
                reply_message_id: req.reply_message_id.clone(),
                mentions: req.mentions.clone(),
                is_forwarded: req.is_forwarded,
                duration_secs: req.duration,
                message_id: None,
            })
            .await?;

        let ctx = if req.reply_message_id.is_some() || !req.mentions.is_empty() {
            serde_json::json!({
                "reply_message_id": req.reply_message_id,
                "mentions": req.mentions,
            })
            .to_string()
        } else {
            String::new()
        };

        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: req.message,
                media_type: "",
                filename: "",
                mime_type: "",
                file_length: 0,
                context_metadata: ctx,
            },
        )
        .await;

        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "message processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[derive(Default)]
struct ParsedMediaInput {
    phone: String,
    caption: Option<String>,
    filename: Option<String>,
    mime_type: Option<String>,
    reply_message_id: Option<String>,
    view_once: bool,
    compress: bool,
    ptt: bool,
    is_forwarded: bool,
    duration: Option<u32>,
    media_duration: Option<u32>,
    bytes: Option<Bytes>,
    remote_url: Option<String>,
    base64_str: Option<String>,
    scheduled_at: Option<String>,
    timezone: Option<String>,
    recurrence: Option<String>,
    weekdays: Vec<u32>,
    day_of_month: Option<u32>,
    end_at: Option<String>,
    occurrence_limit: Option<u32>,
    hash_material: Vec<u8>,
}

fn default_mime(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image/jpeg",
        MediaKind::Video => "video/mp4",
        MediaKind::Audio => "audio/ogg; codecs=opus",
        MediaKind::File => "application/octet-stream",
        MediaKind::Sticker => "image/webp",
    }
}

fn kind_name(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image",
        MediaKind::Video => "video",
        MediaKind::Audio => "audio",
        MediaKind::File => "file",
        MediaKind::Sticker => "sticker",
    }
}

async fn parse_media_request(
    req: Request<Body>,
    kind: MediaKind,
    max_file_size: usize,
) -> Result<ParsedMediaInput, ApiErrorResponse> {
    let ct = req
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();

    if ct.starts_with("multipart/form-data") {
        use axum::extract::FromRequest;
        let mut multipart = Multipart::from_request(req, &())
            .await
            .map_err(|e| ApiErrorResponse(AppError::InvalidRequest(format!("invalid multipart body: {e}"))))?;

        let mut parsed = ParsedMediaInput {
            compress: true,
            ..Default::default()
        };
        let expected_field = kind_name(kind);

        while let Some(field) = multipart.next_field().await? {
            let name = field.name().unwrap_or("").to_string();
            match name.as_str() {
                "phone" => parsed.phone = field.text().await?,
                "caption" => parsed.caption = Some(field.text().await?).filter(|s| !s.is_empty()),
                "filename" => parsed.filename = Some(field.text().await?).filter(|s| !s.is_empty()),
                "mime_type" => parsed.mime_type = Some(field.text().await?).filter(|s| !s.is_empty()),
                "reply_message_id" => {
                    parsed.reply_message_id = Some(field.text().await?).filter(|s| !s.is_empty())
                }
                "view_once" => {
                    let v = field.text().await?;
                    parsed.view_once = matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
                }
                "compress" => {
                    let v = field.text().await?;
                    parsed.compress = matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
                }
                "ptt" => {
                    let v = field.text().await?;
                    parsed.ptt = matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
                }
                "is_forwarded" => {
                    let v = field.text().await?;
                    parsed.is_forwarded = matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes");
                }
                "duration" => {
                    let v = field.text().await?;
                    if !v.trim().is_empty() {
                        parsed.duration = v.trim().parse::<u32>().ok();
                    }
                }
                "media_duration" => {
                    let v = field.text().await?;
                    if !v.trim().is_empty() {
                        parsed.media_duration = v.trim().parse::<u32>().ok();
                    }
                }
                "scheduled_at" => {
                    parsed.scheduled_at = Some(field.text().await?).filter(|s| !s.trim().is_empty())
                }
                "timezone" => {
                    parsed.timezone = Some(field.text().await?).filter(|s| !s.trim().is_empty())
                }
                "recurrence" => {
                    parsed.recurrence = Some(field.text().await?).filter(|s| !s.trim().is_empty())
                }
                "weekdays" => {
                    let v = field.text().await?;
                    if let Ok(arr) = serde_json::from_str::<Vec<u32>>(&v) {
                        parsed.weekdays = arr;
                    }
                }
                "day_of_month" => {
                    let v = field.text().await?;
                    parsed.day_of_month = v.trim().parse::<u32>().ok();
                }
                "end_at" => parsed.end_at = Some(field.text().await?).filter(|s| !s.trim().is_empty()),
                "occurrence_limit" => {
                    let v = field.text().await?;
                    parsed.occurrence_limit = v.trim().parse::<u32>().ok();
                }
                "image_url" | "video_url" | "audio_url" | "file_url" | "sticker_url" | "media_url" => {
                    parsed.remote_url = Some(field.text().await?).filter(|s| !s.trim().is_empty());
                }
                "content_base64" | "data_base64" => {
                    parsed.base64_str = Some(field.text().await?).filter(|s| !s.trim().is_empty());
                }
                other
                    if other == expected_field
                        || (kind == MediaKind::File && other == "document")
                        || other == "media" =>
                {
                    let fname = field.file_name().map(ToString::to_string);
                    let fmime = field.content_type().map(ToString::to_string);
                    let bytes = field.bytes().await?;
                    if bytes.len() > max_file_size {
                        return Err(ApiErrorResponse(AppError::PayloadTooLarge(format!(
                            "uploaded media exceeds max_file_size ({max_file_size} bytes)"
                        ))));
                    }
                    if parsed.filename.is_none() {
                        parsed.filename = fname;
                    }
                    if parsed.mime_type.is_none() {
                        parsed.mime_type = fmime;
                    }
                    parsed.bytes = Some(bytes);
                }
                _ => {}
            }
        }

        let mut hm = Vec::new();
        hm.extend_from_slice(kind.as_str().as_bytes());
        hm.push(0);
        hm.extend_from_slice(parsed.phone.as_bytes());
        hm.push(0);
        hm.extend_from_slice(expected_field.as_bytes());
        hm.push(0);
        if let Some(ref c) = parsed.caption {
            hm.extend_from_slice(c.as_bytes());
        }
        hm.push(0);
        if let Some(ref f) = parsed.filename {
            hm.extend_from_slice(f.as_bytes());
        }
        hm.push(0);
        if let Some(ref m) = parsed.mime_type {
            hm.extend_from_slice(m.as_bytes());
        }
        hm.push(0);
        if let Some(ref r) = parsed.reply_message_id {
            hm.extend_from_slice(r.as_bytes());
        }
        hm.push(0);
        hm.push(u8::from(parsed.view_once));
        hm.push(u8::from(parsed.compress));
        hm.push(u8::from(parsed.ptt));
        hm.push(u8::from(parsed.is_forwarded));
        hm.push(0);
        if let Some(d) = parsed.duration {
            hm.extend_from_slice(d.to_string().as_bytes());
        }
        hm.push(0);
        if let Some(md) = parsed.media_duration {
            hm.extend_from_slice(md.to_string().as_bytes());
        }
        hm.push(0);
        if let Some(ref s) = parsed.scheduled_at {
            hm.extend_from_slice(s.as_bytes());
        }
        hm.push(0);
        if let Some(ref tz) = parsed.timezone {
            hm.extend_from_slice(tz.as_bytes());
        }
        hm.push(0);
        if let Some(ref rec) = parsed.recurrence {
            hm.extend_from_slice(rec.as_bytes());
        }
        hm.push(0);
        if let Ok(wd) = serde_json::to_string(&parsed.weekdays) {
            hm.extend_from_slice(wd.as_bytes());
        }
        hm.push(0);
        if let Some(dom) = parsed.day_of_month {
            hm.extend_from_slice(dom.to_string().as_bytes());
        }
        hm.push(0);
        if let Some(ref ea) = parsed.end_at {
            hm.extend_from_slice(ea.as_bytes());
        }
        hm.push(0);
        if let Some(ol) = parsed.occurrence_limit {
            hm.extend_from_slice(ol.to_string().as_bytes());
        }
        hm.push(0);
        if let Some(ref b) = parsed.bytes {
            hm.extend_from_slice(sha256_hex(b).as_bytes());
        } else if let Some(ref u) = parsed.remote_url {
            hm.extend_from_slice(u.as_bytes());
        } else if let Some(ref b64) = parsed.base64_str {
            hm.extend_from_slice(sha256_hex(b64.as_bytes()).as_bytes());
        }
        parsed.hash_material = hm;
        return Ok(parsed);
    }

    if ct.is_empty() || ct.starts_with("application/json") {
        let body_bytes = axum::body::to_bytes(req.into_body(), max_file_size + 1024 * 1024)
            .await
            .map_err(|e| ApiErrorResponse(AppError::PayloadTooLarge(format!("request body too large: {e}"))))?;
        let json_req: SendMediaJsonRequest = serde_json::from_slice(&body_bytes)?;
        let remote_url = match kind {
            MediaKind::Image => json_req.image_url.or(json_req.media_url),
            MediaKind::Video => json_req.video_url.or(json_req.media_url),
            MediaKind::Audio => json_req.audio_url.or(json_req.media_url),
            MediaKind::File => json_req.file_url.or(json_req.media_url),
            MediaKind::Sticker => json_req.sticker_url.or(json_req.media_url),
        };
        let base64_str = json_req.content_base64.or(json_req.data_base64);

        let mut hm = Vec::with_capacity(kind.as_str().len() + 1 + body_bytes.len());
        hm.extend_from_slice(kind.as_str().as_bytes());
        hm.push(0);
        hm.extend_from_slice(&body_bytes);

        return Ok(ParsedMediaInput {
            phone: json_req.phone,
            caption: json_req.caption,
            filename: json_req.filename,
            mime_type: json_req.mime_type,
            reply_message_id: json_req.reply_message_id,
            view_once: json_req.view_once,
            compress: json_req.compress,
            ptt: json_req.ptt,
            is_forwarded: json_req.is_forwarded,
            duration: json_req.duration,
            media_duration: json_req.media_duration,
            bytes: None,
            remote_url,
            base64_str,
            scheduled_at: json_req.scheduled_at,
            timezone: json_req.timezone,
            recurrence: json_req.recurrence,
            weekdays: json_req.weekdays,
            day_of_month: json_req.day_of_month,
            end_at: json_req.end_at,
            occurrence_limit: json_req.occurrence_limit,
            hash_material: hm,
        });
    }

    Err(ApiErrorResponse(AppError::InvalidRequest(format!(
        "unsupported Content-Type '{ct}'; expected multipart/form-data or application/json"
    ))))
}

async fn handle_send_media(
    state: AppState,
    headers: HeaderMap,
    query: SendDeviceQuery,
    kind: MediaKind,
    req: Request<Body>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let parsed = parse_media_request(req, kind, state.config.max_file_size).await?;

    let active_idemp = match check_idempotency(
        &state,
        "send",
        &record.device_id,
        &headers,
        &parsed.hash_material,
    )
    .await?
    {
        IdempotencyCheck::Proceed(a) => a,
        IdempotencyCheck::Replay(resp) => return Ok(resp),
    };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&parsed.phone)?;
        let snap = client.status().await;

        if parsed
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            let data_base64 = if let Some(ref b) = parsed.bytes {
                Some(base64::engine::general_purpose::STANDARD.encode(b))
            } else if let Some(ref b64) = parsed.base64_str {
                let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(stripped)
                    .map_err(|e| AppError::InvalidRequest(format!("invalid base64 media: {e}")))?;
                if decoded.len() > state.config.max_file_size {
                    return Err(AppError::PayloadTooLarge(format!(
                        "media exceeds max_file_size ({} bytes)",
                        state.config.max_file_size
                    )));
                }
                Some(stripped.to_string())
            } else {
                None
            };

            let media_url = if data_base64.is_none() {
                let url = parsed
                    .remote_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| {
                        AppError::InvalidRequest(
                            "media upload, content_base64, or media URL is required".to_string(),
                        )
                    })?;
                let _ = validate_outbound_url(url, state.config.allow_private_urls).await?;
                Some(url.to_string())
            } else {
                None
            };

            let mime_type = parsed
                .mime_type
                .clone()
                .unwrap_or_else(|| default_mime(kind).to_string());
            let payload_json = serde_json::to_string(&ScheduledMediaPayload {
                caption: parsed.caption.clone(),
                filename: parsed.filename.clone(),
                mime_type,
                data_base64,
                media_url,
                view_once: parsed.view_once,
                compress: parsed.compress,
                ptt: parsed.ptt,
                media_duration: parsed.media_duration,
            })?;

            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                kind_name(kind),
                payload_json,
                ScheduleOpts {
                    scheduled_at: parsed.scheduled_at.as_deref(),
                    timezone: parsed.timezone.as_deref(),
                    recurrence: parsed.recurrence.as_deref(),
                    weekdays: &parsed.weekdays,
                    day_of_month: parsed.day_of_month,
                    end_at: parsed.end_at.as_deref(),
                    occurrence_limit: parsed.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let (data, fetched_mime, fetched_name) = if let Some(b) = parsed.bytes {
            (b, None, None)
        } else if let Some(b64) = parsed.base64_str.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
            let decoded = base64::engine::general_purpose::STANDARD
                .decode(stripped)
                .map_err(|e| AppError::InvalidRequest(format!("invalid base64 media: {e}")))?;
            if decoded.len() > state.config.max_file_size {
                return Err(AppError::PayloadTooLarge(format!(
                    "media exceeds max_file_size ({} bytes)",
                    state.config.max_file_size
                )));
            }
            (Bytes::from(decoded), None, None)
        } else if let Some(url) = parsed.remote_url.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let fetched = fetch_remote_media(
                url,
                state.config.max_file_size,
                state.config.allow_private_urls,
            )
            .await?;
            (fetched.bytes, fetched.mime_type, fetched.filename)
        } else {
            return Err(AppError::InvalidRequest(
                "media upload, content_base64, or media URL is required".to_string(),
            ));
        };

        if data.is_empty() {
            return Err(AppError::InvalidRequest(
                "media payload must not be empty".to_string(),
            ));
        }

        let filename = parsed.filename.or(fetched_name);
        let mime_type = parsed
            .mime_type
            .or(fetched_mime)
            .unwrap_or_else(|| default_mime(kind).to_string());
        let file_len = data.len() as i64;
        let caption_str = parsed.caption.clone().unwrap_or_default();
        let filename_str = filename.clone().unwrap_or_default();

        let outcome = client
            .send_media(SendMediaCmd {
                phone: recipient,
                kind,
                data,
                filename,
                mime_type: mime_type.clone(),
                caption: parsed.caption,
                reply_message_id: parsed.reply_message_id.clone(),
                view_once: parsed.view_once,
                compress: parsed.compress,
                ptt: parsed.ptt,
                is_forwarded: parsed.is_forwarded,
                duration_secs: parsed.duration,
                media_duration_secs: parsed.media_duration,
                reused_upload: None,
                message_id: None,
            })
            .await?;

        let ctx = if parsed.reply_message_id.is_some() {
            serde_json::json!({
                "reply_message_id": parsed.reply_message_id,
                "mentions": Vec::<String>::new(),
            })
            .to_string()
        } else {
            String::new()
        };
        let media_type = if kind == MediaKind::Audio && parsed.ptt {
            "ptt"
        } else {
            kind.as_str()
        };

        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: caption_str,
                media_type,
                filename: &filename_str,
                mime_type: &mime_type,
                file_length: file_len,
                context_metadata: ctx,
            },
        )
        .await;

        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "media processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[utoipa::path(
    post,
    path = "/send/image",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body(
        content(
            (SendMediaMultipartSchema = "multipart/form-data"),
            (SendMediaJsonRequest = "application/json")
        )
    ),
    responses((status = 200, description = "Image sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_image(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    req: Request<Body>,
) -> Result<Response, ApiErrorResponse> {
    handle_send_media(state, headers, query, MediaKind::Image, req).await
}

#[utoipa::path(
    post,
    path = "/send/video",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body(
        content(
            (SendMediaMultipartSchema = "multipart/form-data"),
            (SendMediaJsonRequest = "application/json")
        )
    ),
    responses((status = 200, description = "Video sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_video(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    req: Request<Body>,
) -> Result<Response, ApiErrorResponse> {
    handle_send_media(state, headers, query, MediaKind::Video, req).await
}

#[utoipa::path(
    post,
    path = "/send/audio",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body(
        content(
            (SendMediaMultipartSchema = "multipart/form-data"),
            (SendMediaJsonRequest = "application/json")
        )
    ),
    responses((status = 200, description = "Audio sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_audio(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    req: Request<Body>,
) -> Result<Response, ApiErrorResponse> {
    handle_send_media(state, headers, query, MediaKind::Audio, req).await
}

#[utoipa::path(
    post,
    path = "/send/file",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body(
        content(
            (SendMediaMultipartSchema = "multipart/form-data"),
            (SendMediaJsonRequest = "application/json")
        )
    ),
    responses((status = 200, description = "File/document sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_file(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    req: Request<Body>,
) -> Result<Response, ApiErrorResponse> {
    handle_send_media(state, headers, query, MediaKind::File, req).await
}

#[utoipa::path(
    post,
    path = "/send/sticker",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body(
        content(
            (SendMediaMultipartSchema = "multipart/form-data"),
            (SendMediaJsonRequest = "application/json")
        )
    ),
    responses((status = 200, description = "Sticker sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_sticker(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    req: Request<Body>,
) -> Result<Response, ApiErrorResponse> {
    handle_send_media(state, headers, query, MediaKind::Sticker, req).await
}

#[utoipa::path(
    post,
    path = "/send/contact",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body = SendContactRequest,
    responses((status = 200, description = "Contact card sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_contact(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendContactRequest>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target_bytes = serde_json::to_vec(&req)?;
    let active_idemp =
        match check_idempotency(&state, "send", &record.device_id, &headers, &target_bytes).await? {
            IdempotencyCheck::Proceed(a) => a,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&req.phone)?;
        let snap = client.status().await;
        let cmd = SendContactCmd {
            phone: recipient.clone(),
            contact_name: req.contact_name.clone(),
            contact_phone: req.contact_phone.clone(),
            message_id: None,
        };

        if req
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                "contact",
                serde_json::to_string(&cmd)?,
                ScheduleOpts {
                    scheduled_at: req.scheduled_at.as_deref(),
                    timezone: req.timezone.as_deref(),
                    recurrence: req.recurrence.as_deref(),
                    weekdays: &req.weekdays,
                    day_of_month: req.day_of_month,
                    end_at: req.end_at.as_deref(),
                    occurrence_limit: req.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let preview = format!("{}: {}", cmd.contact_name, cmd.contact_phone);
        let outcome = client.send_contact(cmd).await?;
        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: preview,
                media_type: "contact",
                filename: "",
                mime_type: "",
                file_length: 0,
                context_metadata: String::new(),
            },
        )
        .await;
        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "contact processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[utoipa::path(
    post,
    path = "/send/link",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body = SendLinkRequest,
    responses((status = 200, description = "Link message sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_link(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendLinkRequest>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target_bytes = serde_json::to_vec(&req)?;
    let active_idemp =
        match check_idempotency(&state, "send", &record.device_id, &headers, &target_bytes).await? {
            IdempotencyCheck::Proceed(a) => a,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&req.phone)?;
        let snap = client.status().await;
        let cmd = SendLinkCmd {
            phone: recipient.clone(),
            link: req.link.clone(),
            caption: req.caption.clone(),
            message_id: None,
        };

        if req
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                "link",
                serde_json::to_string(&cmd)?,
                ScheduleOpts {
                    scheduled_at: req.scheduled_at.as_deref(),
                    timezone: req.timezone.as_deref(),
                    recurrence: req.recurrence.as_deref(),
                    weekdays: &req.weekdays,
                    day_of_month: req.day_of_month,
                    end_at: req.end_at.as_deref(),
                    occurrence_limit: req.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let preview = match &cmd.caption {
            Some(c) if !c.is_empty() => format!("{c}\n{}", cmd.link),
            _ => cmd.link.clone(),
        };
        let outcome = client.send_link(cmd).await?;
        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: preview,
                media_type: "",
                filename: "",
                mime_type: "",
                file_length: 0,
                context_metadata: String::new(),
            },
        )
        .await;
        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "link processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[utoipa::path(
    post,
    path = "/send/location",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body = SendLocationRequest,
    responses((status = 200, description = "Location message sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_location(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendLocationRequest>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target_bytes = serde_json::to_vec(&req)?;
    let active_idemp =
        match check_idempotency(&state, "send", &record.device_id, &headers, &target_bytes).await? {
            IdempotencyCheck::Proceed(a) => a,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&req.phone)?;
        let snap = client.status().await;
        let cmd = SendLocationCmd {
            phone: recipient.clone(),
            latitude: req.latitude,
            longitude: req.longitude,
            name: req.name.clone(),
            address: req.address.clone(),
            message_id: None,
        };

        if req
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                "location",
                serde_json::to_string(&cmd)?,
                ScheduleOpts {
                    scheduled_at: req.scheduled_at.as_deref(),
                    timezone: req.timezone.as_deref(),
                    recurrence: req.recurrence.as_deref(),
                    weekdays: &req.weekdays,
                    day_of_month: req.day_of_month,
                    end_at: req.end_at.as_deref(),
                    occurrence_limit: req.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let preview = format!("{:.6},{:.6}", cmd.latitude, cmd.longitude);
        let outcome = client.send_location(cmd).await?;
        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: preview,
                media_type: "location",
                filename: "",
                mime_type: "",
                file_length: 0,
                context_metadata: String::new(),
            },
        )
        .await;
        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "location processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[utoipa::path(
    post,
    path = "/send/poll",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body = SendPollRequest,
    responses((status = 200, description = "Poll sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_poll(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendPollRequest>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target_bytes = serde_json::to_vec(&req)?;
    let active_idemp =
        match check_idempotency(&state, "send", &record.device_id, &headers, &target_bytes).await? {
            IdempotencyCheck::Proceed(a) => a,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&req.phone)?;
        let snap = client.status().await;
        let cmd = SendPollCmd {
            phone: recipient.clone(),
            question: req.question.clone(),
            options: req.options.clone(),
            max_answer: req.max_answer,
            message_id: None,
        };

        if req
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                "poll",
                serde_json::to_string(&cmd)?,
                ScheduleOpts {
                    scheduled_at: req.scheduled_at.as_deref(),
                    timezone: req.timezone.as_deref(),
                    recurrence: req.recurrence.as_deref(),
                    weekdays: &req.weekdays,
                    day_of_month: req.day_of_month,
                    end_at: req.end_at.as_deref(),
                    occurrence_limit: req.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let preview = cmd.question.clone();
        let outcome = client.send_poll(cmd).await?;
        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: preview,
                media_type: "poll",
                filename: "",
                mime_type: "",
                file_length: 0,
                context_metadata: String::new(),
            },
        )
        .await;
        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "poll processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[utoipa::path(
    post,
    path = "/send/interactive",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector"),
        ("Idempotency-Key" = Option<String>, Header, description = "Optional idempotency key (24h TTL)")
    ),
    request_body = SendInteractiveRequest,
    responses((status = 200, description = "Interactive message sent or scheduled", body = inline(ApiResponse<SendOutcomeResponse>)))
)]
pub async fn send_interactive(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendInteractiveRequest>,
) -> Result<Response, ApiErrorResponse> {
    let (record, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let target_bytes = serde_json::to_vec(&req)?;
    let active_idemp =
        match check_idempotency(&state, "send", &record.device_id, &headers, &target_bytes).await? {
            IdempotencyCheck::Proceed(a) => a,
            IdempotencyCheck::Replay(resp) => return Ok(resp),
        };
    let idemp_key = extract_idempotency_key(&headers);

    let res: Result<SendOutcomeResponse, AppError> = async {
        let recipient = normalize_jid(&req.phone)?;
        let snap = client.status().await;
        let cmd = SendInteractiveCmd {
            phone: recipient.clone(),
            body: req.body.clone(),
            footer: req.footer.clone(),
            buttons: req.buttons.clone(),
            cards: req.cards.clone(),
            message_id: None,
        };

        if req
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
        {
            return create_schedule_for_send(
                &state,
                &record.device_id,
                &snap.jid,
                &recipient,
                "interactive",
                serde_json::to_string(&cmd)?,
                ScheduleOpts {
                    scheduled_at: req.scheduled_at.as_deref(),
                    timezone: req.timezone.as_deref(),
                    recurrence: req.recurrence.as_deref(),
                    weekdays: &req.weekdays,
                    day_of_month: req.day_of_month,
                    end_at: req.end_at.as_deref(),
                    occurrence_limit: req.occurrence_limit,
                },
                idemp_key,
            )
            .await;
        }

        let preview = cmd.body.clone();
        let outcome = client.send_interactive(cmd).await?;
        persist_sent_message(
            &state,
            PersistSentParams {
                device_id: &record.device_id,
                own_jid: &snap.jid,
                own_push_name: &snap.push_name,
                outcome: &outcome,
                content: preview,
                media_type: "",
                filename: "",
                mime_type: "",
                file_length: 0,
                context_metadata: String::new(),
            },
        )
        .await;
        Ok(SendOutcomeResponse::from(outcome))
    }
    .await;

    match res {
        Ok(outcome) => finish_idempotency_ok(&state, active_idemp, "interactive message processed", outcome).await,
        Err(err) => {
            release_idempotency_on_err(&state, active_idemp).await;
            Err(ApiErrorResponse(err))
        }
    }
}

#[utoipa::path(
    post,
    path = "/send/presence",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = SendPresenceRequest,
    responses((status = 200, description = "Presence updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn send_presence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendPresenceRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let available = match req.presence_type.trim().to_ascii_lowercase().as_str() {
        "available" => true,
        "unavailable" => false,
        other => {
            return Err(ApiErrorResponse(AppError::InvalidRequest(format!(
                "invalid presence type '{other}'; expected 'available' or 'unavailable'"
            ))));
        }
    };
    client.send_presence(available).await?;
    Ok(ApiJson::empty("presence updated"))
}

#[utoipa::path(
    post,
    path = "/send/chat-presence",
    tag = "Send",
    security(("basic_auth" = [])),
    params(
        SendDeviceQuery,
        ("X-Device-Id" = Option<String>, Header, description = "Optional device ID selector")
    ),
    request_body = SendChatPresenceRequest,
    responses((status = 200, description = "Chat presence updated", body = inline(ApiResponse<serde_json::Value>)))
)]
pub async fn send_chat_presence(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<SendDeviceQuery>,
    AppJson(req): AppJson<SendChatPresenceRequest>,
) -> ApiResult<serde_json::Value> {
    let (_, client) = resolve_device(&state, &headers, query.device_id.as_deref()).await?;
    let chat_jid = normalize_jid(&req.phone)?;
    client.send_chat_presence(&chat_jid, req.action).await?;
    Ok(ApiJson::empty("chat presence updated"))
}
