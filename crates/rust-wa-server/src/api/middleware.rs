use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use bytes::Bytes;
use rust_wa_core::db::idempotency::{IdempotencyRepo, IdempotencyReserveResult};
use rust_wa_core::domain::{ApiResponse, DeviceRecord, sha256_hex};
use rust_wa_core::error::{AppError, ErrorResponseBody};
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_core::traits::DeviceClient;
use serde::Serialize;

use crate::api::response::ApiErrorResponse;
use crate::state::AppState;

pub async fn metrics_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    state.metrics.inc_http_request();
    let resp = next.run(req).await;
    if resp.status().is_client_error() || resp.status().is_server_error() {
        state.metrics.inc_http_error();
    }
    resp
}

pub async fn basic_auth_middleware(
    State(state): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let creds = match state.config.parsed_basic_auth() {
        Ok(c) => c,
        Err(err) => return ApiErrorResponse(err).into_response(),
    };

    if creds.is_empty() {
        return next.run(req).await;
    }

    let path = req.uri().path();
    if path == "/health" {
        return next.run(req).await;
    }

    if let Some(auth_header) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some((user, pass)) = parse_basic_auth_header(auth_header) {
            match state.config.verify_basic_auth(&user, &pass) {
                Ok(true) => return next.run(req).await,
                Ok(false) => return unauthorized_response("invalid basic auth credentials"),
                Err(err) => return ApiErrorResponse(err).into_response(),
            }
        }
        return unauthorized_response("invalid Authorization header format");
    }

    // Allow `/ws?ticket=...` to reach the WebSocket handler which atomically validates & consumes
    // the single-use ticket.
    if path == "/ws"
        && let Some(query) = req.uri().query()
        && query_has_nonempty_param(query, "ticket")
    {
        return next.run(req).await;
    }

    unauthorized_response("authentication required")
}

fn unauthorized_response(msg: &str) -> Response {
    let err = AppError::Unauthorized(msg.to_string());
    let mut resp = (StatusCode::UNAUTHORIZED, Json(err.to_error_response())).into_response();
    resp.headers_mut().insert(
        header::WWW_AUTHENTICATE,
        HeaderValue::from_static("Basic realm=\"rust-wa\""),
    );
    resp
}

fn parse_basic_auth_header(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    let (scheme, encoded) = trimmed.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let decoded_bytes = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let decoded = String::from_utf8(decoded_bytes).ok()?;
    let (user, pass) = decoded.split_once(':')?;
    Some((user.to_string(), pass.to_string()))
}

fn query_has_nonempty_param(query: &str, key: &str) -> bool {
    url::form_urlencoded::parse(query.as_bytes())
        .any(|(k, v)| k == key && !v.trim().is_empty())
}

/// Percent-decode `%XX` sequences while preserving literal `+` characters (required by GOWA
/// device IDs and `/send/blasts*` headers).
pub fn percent_decode_preserving_plus(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn extract_candidate_device_id(
    headers: &HeaderMap,
    query_device_id: Option<&str>,
) -> Option<String> {
    if let Some(raw) = headers.get("x-device-id").and_then(|v| v.to_str().ok()) {
        let decoded = percent_decode_preserving_plus(raw);
        let trimmed = decoded.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    query_device_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub async fn resolve_device(
    state: &AppState,
    headers: &HeaderMap,
    query_device_id: Option<&str>,
) -> Result<(DeviceRecord, Arc<dyn DeviceClient>), ApiErrorResponse> {
    let candidate = extract_candidate_device_id(headers, query_device_id);
    state
        .device_manager
        .resolve_device_with_record(candidate.as_deref())
        .await
        .map_err(ApiErrorResponse)
}

pub fn extract_idempotency_key(headers: &HeaderMap) -> Option<String> {
    headers
        .get("idempotency-key")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

pub enum IdempotencyCheck {
    Proceed(Option<ActiveIdempotency>),
    Replay(Response),
}

pub struct ActiveIdempotency {
    pub scope: String,
    pub key: String,
}

pub async fn check_idempotency(
    state: &AppState,
    scope_prefix: &str,
    device_id: &str,
    headers: &HeaderMap,
    target_payload_bytes: &[u8],
) -> Result<IdempotencyCheck, ApiErrorResponse> {
    let Some(key) = extract_idempotency_key(headers) else {
        return Ok(IdempotencyCheck::Proceed(None));
    };
    let scope = format!("{scope_prefix}:{device_id}");
    let target_hash = sha256_hex(target_payload_bytes);

    match IdempotencyRepo::check_and_reserve(&state.pool, &scope, &key, &target_hash, 86_400).await? {
        IdempotencyReserveResult::Acquired => {
            Ok(IdempotencyCheck::Proceed(Some(ActiveIdempotency { scope, key })))
        }
        IdempotencyReserveResult::Replay(json_body) => {
            let resp = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json_body))
                .map_err(|e| AppError::Internal(format!("failed to build idempotent replay: {e}")))?;
            Ok(IdempotencyCheck::Replay(resp))
        }
        IdempotencyReserveResult::InFlight => {
            let err_body = ErrorResponseBody {
                code: "IDEMPOTENCY_IN_FLIGHT".to_string(),
                message: "request with this Idempotency-Key is already in progress".to_string(),
                results: None,
            };
            Ok(IdempotencyCheck::Replay(
                (StatusCode::CONFLICT, Json(err_body)).into_response(),
            ))
        }
    }
}

pub async fn finish_idempotency_ok<T: Serialize>(
    state: &AppState,
    active: Option<ActiveIdempotency>,
    message: &str,
    results: T,
) -> Result<Response, ApiErrorResponse> {
    let envelope = ApiResponse::ok(message, results);
    let json_str = serde_json::to_string(&envelope)?;
    if let Some(idemp) = active {
        IdempotencyRepo::store_response(&state.pool, &idemp.scope, &idemp.key, &json_str).await?;
    }
    let resp = Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(json_str))
        .map_err(|e| AppError::Internal(format!("failed to build json response: {e}")))?;
    Ok(resp)
}

pub async fn release_idempotency_on_err(state: &AppState, active: Option<ActiveIdempotency>) {
    if let Some(idemp) = active {
        let _ = IdempotencyRepo::release(&state.pool, &idemp.scope, &idemp.key).await;
    }
}

pub struct FetchedMedia {
    pub bytes: Bytes,
    pub mime_type: Option<String>,
    pub filename: Option<String>,
}

/// SSRF-validated, redirect-disabled, size-bounded remote media downloader (30s timeout).
pub async fn fetch_remote_media(
    url: &str,
    max_file_size: usize,
    allow_private_urls: bool,
) -> Result<FetchedMedia, AppError> {
    let validated = validate_outbound_url(url, allow_private_urls).await?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&validated.host, &validated.resolved_addrs)
        .build()
        .map_err(|e| AppError::Internal(format!("failed to build media HTTP client: {e}")))?;

    let mut resp = client
        .get(validated.url.clone())
        .send()
        .await
        .map_err(|e| AppError::InvalidRequest(format!("failed to fetch remote media URL: {e}")))?;

    if !resp.status().is_success() {
        return Err(AppError::InvalidRequest(format!(
            "remote media URL returned HTTP {}",
            resp.status().as_u16()
        )));
    }

    if let Some(len) = resp.content_length()
        && len as usize > max_file_size
    {
        return Err(AppError::PayloadTooLarge(format!(
            "remote media exceeds max_file_size ({max_file_size} bytes)"
        )));
    }

    let mime_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty());

    let filename = validated
        .url
        .path_segments()
        .and_then(|mut segs| segs.next_back())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| AppError::InvalidRequest(format!("failed reading remote media: {e}")))?
    {
        if buf.len() + chunk.len() > max_file_size {
            return Err(AppError::PayloadTooLarge(format!(
                "remote media exceeds max_file_size ({max_file_size} bytes)"
            )));
        }
        buf.extend_from_slice(&chunk);
    }

    Ok(FetchedMedia {
        bytes: Bytes::from(buf),
        mime_type,
        filename,
    })
}
