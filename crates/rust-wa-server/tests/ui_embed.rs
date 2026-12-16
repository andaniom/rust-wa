mod common;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use serde_json::Value;

use crate::common::TestHarness;

fn extract_asset_paths(html: &str) -> Vec<String> {
    let mut paths = Vec::new();
    for marker in ["src=\"", "href=\""] {
        let mut rest = html;
        while let Some(pos) = rest.find(marker) {
            let after = &rest[pos + marker.len()..];
            if let Some(end) = after.find('"') {
                let candidate = &after[..end];
                if candidate.starts_with("/assets/") {
                    paths.push(candidate.to_string());
                }
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }
    paths
}

#[tokio::test]
async fn embedded_svelte_ui_assets_etag_spa_fallback_and_api_404() {
    let h = TestHarness::new().await;

    // 1. GET / -> 200 text/html with <div id="app" and hashed assets
    let (st, hdrs, bytes) = h.request(Method::GET, "/", &[], Body::empty()).await;
    assert_eq!(st, StatusCode::OK);
    let ct = hdrs
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("text/html"), "expected text/html, got {ct}");
    let index_html = String::from_utf8(bytes.to_vec()).expect("utf-8 index.html");
    assert!(index_html.contains("<div id=\"app\""));

    let asset_paths = extract_asset_paths(&index_html);
    let js_path = asset_paths
        .iter()
        .find(|p| p.ends_with(".js"))
        .expect("index.html must reference a hashed .js asset");
    let css_path = asset_paths
        .iter()
        .find(|p| p.ends_with(".css"))
        .expect("index.html must reference a hashed .css asset");

    // 2. Fetch .js and .css -> 200, proper Content-Type, ETag present, If-None-Match -> 304
    for (path, expected_ct_substr) in [(js_path, "javascript"), (css_path, "css")] {
        let (st, asset_hdrs, asset_bytes) =
            h.request(Method::GET, path, &[], Body::empty()).await;
        assert_eq!(st, StatusCode::OK, "failed fetching {path}");
        assert!(!asset_bytes.is_empty());
        let asset_ct = asset_hdrs
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(
            asset_ct.to_ascii_lowercase().contains(expected_ct_substr),
            "expected {expected_ct_substr} for {path}, got {asset_ct}"
        );
        let etag = asset_hdrs
            .get(header::ETAG)
            .and_then(|v| v.to_str().ok())
            .expect("ETag header must be present")
            .to_string();

        let (st_304, _, body_304) = h
            .request(
                Method::GET,
                path,
                &[(header::IF_NONE_MATCH.as_str(), &etag)],
                Body::empty(),
            )
            .await;
        assert_eq!(st_304, StatusCode::NOT_MODIFIED);
        assert!(body_304.is_empty());
    }

    // 3. SPA fallback for extensionless client route
    let (st, spa_hdrs, spa_bytes) = h
        .request(Method::GET, "/some/spa/route", &[], Body::empty())
        .await;
    assert_eq!(st, StatusCode::OK);
    let spa_ct = spa_hdrs
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(spa_ct.contains("text/html"));
    assert_eq!(
        String::from_utf8_lossy(&spa_bytes),
        index_html,
        "SPA fallback must serve index.html"
    );

    // 4. Unknown API route returns JSON 404
    let (st, api_hdrs, api_bytes) = h
        .request(Method::GET, "/api/does-not-exist", &[], Body::empty())
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let api_ct = api_hdrs
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(api_ct.contains("application/json"));
    let api_json: Value = serde_json::from_slice(&api_bytes).expect("JSON 404 body");
    assert_eq!(api_json["code"], "NOT_FOUND");
}
