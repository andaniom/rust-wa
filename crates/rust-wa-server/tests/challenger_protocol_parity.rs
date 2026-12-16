mod common;

use std::collections::BTreeSet;
use std::io::Write;
use std::process::{Command, Stdio};

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use rust_wa_core::config::Config;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::common::TestHarness;

#[tokio::test]
async fn openapi_spec_covers_all_rest_routes_and_dual_media_bodies() {
    let h = TestHarness::new().await;
    let (status, _, spec) = h
        .request_json(Method::GET, "/openapi.json", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);

    let paths = spec["paths"].as_object().expect("openapi.json paths object");
    let mut ops = BTreeSet::new();
    for (path, item) in paths {
        for method in ["get", "post", "put", "patch", "delete"] {
            if item.get(method).is_some() {
                ops.insert((method.to_ascii_uppercase(), path.clone()));
            }
        }
    }

    assert!(
        ops.len() >= 100,
        "expected full REST API surface in /openapi.json, found {} operations",
        ops.len()
    );

    // Dual Content-Type bodies on media send routes
    for path in [
        "/send/image",
        "/send/video",
        "/send/audio",
        "/send/file",
        "/send/sticker",
    ] {
        let content = spec["paths"][path]["post"]["requestBody"]["content"]
            .as_object()
            .unwrap_or_else(|| panic!("missing requestBody content for {path}"));
        assert!(
            content.contains_key("multipart/form-data"),
            "{path} missing multipart/form-data schema"
        );
        assert!(
            content.contains_key("application/json"),
            "{path} missing application/json schema"
        );
    }
}

/// Reproduces the frontend `DeviceWebhookModal.svelte` wire bug:
/// When the user blanks out Target URL ("Target URL (blank clears override)"),
/// `DeviceWebhookModal.svelte` sends `PATCH /devices/{id}/webhook` with `{"webhook_url": null, ...}`.
/// Backend currently deserializes `webhook_url: Option<String>` as `None` (no-op) instead of clearing it.
#[tokio::test]
async fn patch_device_webhook_null_url_clears_override() {
    let h = TestHarness::new().await;

    let (status, _, created) = h
        .request_json(
            Method::POST,
            "/devices",
            &[],
            Some(&json!({
                "device_id": "wh-clear-test",
                "webhook_url": "http://127.0.0.1:9999/hook",
                "webhook_secret": "secret-123"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        created["results"]["webhook_url"],
        "http://127.0.0.1:9999/hook"
    );

    // Exact payload sent by frontend/src/components/DeviceWebhookModal.svelte when Target URL is cleared
    let (status, _, patched) = h
        .request_json(
            Method::PATCH,
            "/devices/wh-clear-test/webhook",
            &[],
            Some(&json!({
                "webhook_url": Value::Null,
                "webhook_events": [],
                "webhook_insecure_skip_verify": false
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        patched["results"]["webhook_url"],
        Value::Null,
        "PATCH /devices/{{id}}/webhook with webhook_url: null must clear the per-device override"
    );

    let (status, _, fetched) = h
        .request_json(Method::GET, "/devices/wh-clear-test/webhook", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(fetched["results"]["webhook_url"], Value::Null);
}

#[test]
fn mcp_stdio_stdout_has_only_valid_json_rpc_frames() {
    let bin = env!("CARGO_BIN_EXE_rust-wa");
    let tmp_dir = std::env::temp_dir().join(format!("rust-wa-mcp-stdio-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir).expect("create temp dir");
    let db_path = tmp_dir.join("mcp.db");
    let storage_dir = tmp_dir.join("storage");

    let mut child = Command::new(bin)
        .arg("--mcp-stdio")
        .env("DB_PATH", &db_path)
        .env("STORAGE_DIR", &storage_dir)
        .env("RUST_LOG", "debug")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rust-wa --mcp-stdio");

    let frames = [
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "challenger-test", "version": "0.1.0" }
            }
        }),
        json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_app",
                "arguments": { "action": "list_devices" }
            }
        }),
    ];

    {
        let mut stdin = child.stdin.take().expect("stdin");
        for frame in &frames {
            writeln!(stdin, "{}", serde_json::to_string(frame).unwrap()).unwrap();
        }
        stdin.flush().unwrap();
    }

    let output = child.wait_with_output().expect("wait rust-wa --mcp-stdio");
    let _ = std::fs::remove_dir_all(&tmp_dir);

    assert!(
        output.status.success(),
        "rust-wa --mcp-stdio exited with {:?}; stderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout_str = String::from_utf8(output.stdout).expect("utf-8 stdout");
    let lines: Vec<&str> = stdout_str.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(lines.len(), 3, "expected 3 JSON-RPC responses on stdout, got: {stdout_str}");

    for (idx, line) in lines.iter().enumerate() {
        let parsed: Value = serde_json::from_str(line).unwrap_or_else(|e| {
            panic!("stdout line {idx} is not valid JSON-RPC ({e}): {line:?}")
        });
        assert_eq!(parsed["jsonrpc"], "2.0");
    }

    let stderr_str = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr_str.is_empty(),
        "expected tracing logs to be written to stderr"
    );
}

#[tokio::test]
async fn openapi_wrapper_headers_multipart_and_optional_body_parity() {
    let h = TestHarness::new().await;
    let (status, _, spec) = h
        .request_json(Method::GET, "/openapi.json", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);

    // 1. All 200 JSON responses use inline ApiResponse<T> ({ code, message, results })
    for (method, path) in [
        ("get", "/health"),
        ("get", "/app/info"),
        ("get", "/app/metrics"),
        ("get", "/devices"),
        ("post", "/devices"),
        ("delete", "/devices/{device_id}"),
        ("post", "/send/message"),
        ("post", "/send/image"),
        ("post", "/send/presence"),
        ("get", "/chats"),
        ("post", "/chat/{chat_jid}/read"),
        ("post", "/group"),
        ("get", "/webhooks/deliveries"),
        ("post", "/ws/ticket"),
    ] {
        let schema = &spec["paths"][path][method]["responses"]["200"]["content"]
            ["application/json"]["schema"];
        let props = schema["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("expected inline object schema for {method} {path}: {schema}"));
        assert!(props.contains_key("code"), "{method} {path} missing code");
        assert!(props.contains_key("message"), "{method} {path} missing message");
        assert!(props.contains_key("results"), "{method} {path} missing results");
    }

    // 2. X-Device-Id and Idempotency-Key header params
    let has_header = |path: &str, method: &str, name: &str| {
        spec["paths"][path][method]["parameters"]
            .as_array()
            .is_some_and(|params| {
                params.iter().any(|p| p["in"] == "header" && p["name"] == name)
            })
    };
    for (method, path) in [
        ("post", "/send/message"),
        ("post", "/send/image"),
        ("post", "/send/blasts"),
    ] {
        assert!(has_header(path, method, "X-Device-Id"), "{method} {path} missing X-Device-Id");
        assert!(
            has_header(path, method, "Idempotency-Key"),
            "{method} {path} missing Idempotency-Key"
        );
    }
    for (method, path) in [
        ("get", "/chats"),
        ("post", "/group"),
        ("get", "/user/info"),
        ("post", "/message/{message_id}/reaction"),
        ("get", "/send/schedules"),
        ("get", "/newsletter/info"),
        ("post", "/webhooks/test"),
    ] {
        assert!(has_header(path, method, "X-Device-Id"), "{method} {path} missing X-Device-Id");
    }

    // 3. Expanded multipart schemas
    let schemas = spec["components"]["schemas"]
        .as_object()
        .expect("components.schemas");

    let send_mp = schemas["SendMediaMultipartSchema"]["properties"]
        .as_object()
        .expect("SendMediaMultipartSchema properties");
    for field in [
        "filename",
        "mime_type",
        "media_duration",
        "weekdays",
        "day_of_month",
        "end_at",
        "occurrence_limit",
        "image_url",
        "video_url",
        "audio_url",
        "file_url",
        "sticker_url",
        "media_url",
        "content_base64",
        "data_base64",
        "document",
        "media",
    ] {
        assert!(
            send_mp.contains_key(field),
            "SendMediaMultipartSchema missing {field}"
        );
    }

    for schema_name in ["BlastPreviewMultipartSchema", "CreateBlastMultipartSchema"] {
        let props = schemas[schema_name]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{schema_name} properties"));
        for field in [
            "csv",
            "document",
            "media",
            "media_url",
            "image_url",
            "video_url",
            "file_url",
            "content_base64",
            "data_base64",
        ] {
            assert!(props.contains_key(field), "{schema_name} missing {field}");
        }
    }

    let avatar_mp = schemas["SetAvatarMultipartSchema"]["properties"]
        .as_object()
        .expect("SetAvatarMultipartSchema properties");
    assert!(avatar_mp.contains_key("avatar"));
    assert!(avatar_mp.contains_key("image"));

    // 4. Optional request bodies on POST /webhooks/test and POST /chat/{chat_jid}/history
    for path in ["/webhooks/test", "/chat/{chat_jid}/history"] {
        let rb = &spec["paths"][path]["post"]["requestBody"];
        assert!(rb.is_object(), "{path} missing requestBody: {rb}");
        assert_ne!(
            rb.get("required"),
            Some(&Value::Bool(true)),
            "{path} requestBody must be optional (required != true): {rb}"
        );
    }
}

#[tokio::test]
async fn app_json_rejects_malformed_and_oversized_payloads_with_json_envelope() {
    let h = TestHarness::with_config(Config {
        max_file_size: 512,
        allow_private_urls: true,
        ..Config::default()
    })
    .await;
    h.create_and_pair_device("json-dev", "628111000888", "JsonDev")
        .await;

    // 1. Malformed JSON syntax -> 400 INVALID_REQUEST JSON envelope
    for path in ["/send/message", "/devices", "/webhooks/test"] {
        let (st, hdrs, bytes) = h
            .request(
                Method::POST,
                path,
                &[(header::CONTENT_TYPE.as_str(), "application/json")],
                Body::from("{not-valid-json"),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "path {path}");
        let ct = hdrs
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        assert!(ct.contains("application/json"), "expected json error on {path}, got {ct}");
        let body: Value = serde_json::from_slice(&bytes).expect("json error envelope");
        assert_eq!(body["code"], "INVALID_REQUEST");
    }

    // 2. Missing required JSON field (JsonDataError) -> 400 INVALID_REQUEST JSON envelope
    let (st, _, bytes) = h
        .request(
            Method::POST,
            "/send/message",
            &[(header::CONTENT_TYPE.as_str(), "application/json")],
            Body::from(r#"{"phone":"628222333444"}"#),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let body: Value = serde_json::from_slice(&bytes).expect("json error envelope");
    assert_eq!(body["code"], "INVALID_REQUEST");

    // 3. Oversized JSON payload on send_json_routes -> 413 PAYLOAD_TOO_LARGE JSON envelope
    let big_body = serde_json::to_vec(&json!({
        "phone": "628222333444",
        "message": "X".repeat(1024)
    }))
    .unwrap();
    let (st, hdrs, bytes) = h
        .request(
            Method::POST,
            "/send/message",
            &[(header::CONTENT_TYPE.as_str(), "application/json")],
            Body::from(big_body),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    let ct = hdrs
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.contains("application/json"));
    let body: Value = serde_json::from_slice(&bytes).expect("json 413 envelope");
    assert_eq!(body["code"], "PAYLOAD_TOO_LARGE");

    // 4. Optional body routes accept completely empty bodies (no Content-Type / empty body)
    let (st, _, hist_body) = h
        .request_json(
            Method::POST,
            "/chat/628222333444@s.whatsapp.net/history",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK, "empty history body: {hist_body}");
}
