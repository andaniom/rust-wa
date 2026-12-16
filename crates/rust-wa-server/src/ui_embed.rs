use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::Json;
use rust_embed::RustEmbed;
use rust_wa_core::domain::sha256_hex;
use rust_wa_core::error::AppError;

#[derive(RustEmbed)]
#[folder = "../../frontend/dist"]
pub struct FrontendAssets;

const API_PREFIXES: &[&str] = &[
    "/api",
    "/devices",
    "/send",
    "/message",
    "/user",
    "/chat",
    "/chats",
    "/group",
    "/newsletter",
    "/webhooks",
    "/swagger-ui",
    "/openapi.json",
    "/mcp",
    "/ws",
    "/health",
    "/metrics",
    "/app",
];

fn is_api_path(path: &str) -> bool {
    API_PREFIXES.iter().any(|prefix| {
        path == *prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/'))
    })
}

fn has_file_extension(path: &str) -> bool {
    let last_segment = path.rsplit('/').next().unwrap_or(path);
    !last_segment.is_empty() && last_segment.contains('.')
}

fn etag_matches(headers: &HeaderMap, etag_quoted: &str, etag_raw: &str) -> bool {
    let Some(if_none_match) = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };

    let trimmed = if_none_match.trim();
    if trimmed == "*" {
        return true;
    }

    trimmed.split(',').any(|candidate| {
        let c = candidate.trim().trim_start_matches("W/");
        c == etag_quoted || c.trim_matches('"') == etag_raw
    })
}

fn serve_embedded_file(path: &str, req_headers: &HeaderMap) -> Option<Response> {
    let asset = FrontendAssets::get(path)?;
    let bytes = asset.data.as_ref();
    let hash = sha256_hex(bytes);
    let etag_quoted = format!("\"{hash}\"");

    let mime = mime_guess::from_path(path).first_or_octet_stream();
    let cache_control = if path == "index.html" {
        "no-cache"
    } else if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "public, max-age=3600"
    };

    if etag_matches(req_headers, &etag_quoted, &hash) {
        let mut resp = Response::new(Body::empty());
        *resp.status_mut() = StatusCode::NOT_MODIFIED;
        if let Ok(etag_val) = HeaderValue::from_str(&etag_quoted) {
            resp.headers_mut().insert(header::ETAG, etag_val);
        }
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
        return Some(resp);
    }

    let mut resp = Response::new(Body::from(asset.data.into_owned()));
    *resp.status_mut() = StatusCode::OK;
    if let Ok(ct) = HeaderValue::from_str(mime.as_ref()) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(etag_val) = HeaderValue::from_str(&etag_quoted) {
        resp.headers_mut().insert(header::ETAG, etag_val);
    }
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(cache_control));
    Some(resp)
}

pub async fn serve_spa_or_asset(uri: Uri, headers: HeaderMap) -> Response {
    let raw_path = uri.path();
    let clean = raw_path.trim_start_matches('/');

    // Exact embedded asset lookup
    if !clean.is_empty()
        && let Some(resp) = serve_embedded_file(clean, &headers)
    {
        return resp;
    }

    // Root serves index.html
    if clean.is_empty()
        && let Some(resp) = serve_embedded_file("index.html", &headers)
    {
        return resp;
    }

    // Unknown API paths or missing asset extensions -> JSON 404 NOT_FOUND
    if is_api_path(raw_path) || has_file_extension(raw_path) {
        let err = AppError::NotFound(format!("route '{raw_path}' not found"));
        return (StatusCode::NOT_FOUND, Json(err.to_error_response())).into_response();
    }

    // SPA fallback for extensionless non-API client routes
    if let Some(resp) = serve_embedded_file("index.html", &headers) {
        return resp;
    }

    let err = AppError::NotFound("frontend index.html is missing".to_string());
    (StatusCode::NOT_FOUND, Json(err.to_error_response())).into_response()
}
