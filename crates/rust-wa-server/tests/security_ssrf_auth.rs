mod common;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use rust_wa_core::config::Config;
use serde_json::json;

use crate::common::{TestHarness, TestWsClient, basic_auth_header};

#[tokio::test]
async fn fail_closed_basic_auth_protects_routes_except_health_and_rejects_bad_ws_ticket() {
    // Non-loopback host without APP_BASIC_AUTH must fail closed at startup
    let non_loopback = Config {
        host: "0.0.0.0".to_string(),
        basic_auth: None,
        allow_unauthenticated: false,
        ..Config::default()
    };
    assert!(non_loopback.validate_startup_auth().is_err());

    let h = TestHarness::with_config(Config {
        basic_auth: Some("admin:secret".to_string()),
        allow_private_urls: true,
        ..Config::default()
    })
    .await;

    let valid_auth = basic_auth_header("admin", "secret");
    let bad_auth = basic_auth_header("admin", "wrong");

    // /health is unauthenticated -> 200
    let (st, _, _) = h
        .request(Method::GET, "/health", &[], Body::empty())
        .await;
    assert_eq!(st, StatusCode::OK);

    // Protected routes without auth & with wrong auth -> 401; with valid auth -> 200
    for (method, path, extra_hdrs, body) in [
        (Method::GET, "/devices", vec![], None),
        (Method::GET, "/openapi.json", vec![], None),
        (Method::GET, "/swagger-ui/", vec![], None),
        (Method::GET, "/", vec![], None),
        (Method::POST, "/ws/ticket", vec![], None),
        (
            Method::POST,
            "/mcp",
            vec![
                ("host", "localhost"),
                ("content-type", "application/json"),
                ("accept", "application/json, text/event-stream"),
            ],
            Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": {},
                        "clientInfo": { "name": "auth-test", "version": "1.0.0" }
                    }
                })
                .to_string(),
            ),
        ),
    ] {
        let make_body = || match &body {
            Some(s) => Body::from(s.clone()),
            None => Body::empty(),
        };

        let (st_noauth, _, _) = h
            .request(method.clone(), path, &extra_hdrs, make_body())
            .await;
        assert_eq!(
            st_noauth, StatusCode::UNAUTHORIZED,
            "expected 401 without auth on {method} {path}"
        );

        let mut bad_hdrs = extra_hdrs.clone();
        bad_hdrs.push((header::AUTHORIZATION.as_str(), &bad_auth));
        let (st_bad, _, _) = h
            .request(method.clone(), path, &bad_hdrs, make_body())
            .await;
        assert_eq!(
            st_bad, StatusCode::UNAUTHORIZED,
            "expected 401 with bad auth on {method} {path}"
        );

        let mut ok_hdrs = extra_hdrs.clone();
        ok_hdrs.push((header::AUTHORIZATION.as_str(), &valid_auth));
        let (st_ok, hdrs_ok, _) = h.request(method.clone(), path, &ok_hdrs, make_body()).await;
        if st_ok.is_redirection() && path == "/swagger-ui/" {
            let loc = hdrs_ok
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("/swagger-ui/index.html");
            let (st_redir, _, _) = h
                .request(
                    Method::GET,
                    loc,
                    &[(header::AUTHORIZATION.as_str(), &valid_auth)],
                    Body::empty(),
                )
                .await;
            assert_eq!(st_redir, StatusCode::OK);
        } else {
            assert_eq!(
                st_ok, StatusCode::OK,
                "expected 200 with valid auth on {method} {path}"
            );
        }
    }

    // Invalid WS ticket over real TCP connection returns 401
    let (addr, stop_tx, server_handle) = h.spawn_tcp_server().await;
    let err = TestWsClient::connect(addr, "/ws?ticket=invalid-ticket-xyz", &[])
        .await
        .err()
        .expect("invalid ticket must fail WS upgrade");
    assert_eq!(err.0, 401, "expected HTTP 401 for invalid WS ticket: {err:?}");

    let _ = stop_tx.send(());
    let _ = server_handle.await;
}

#[tokio::test]
async fn ssrf_guard_header_injection_and_device_id_validation() {
    let h = TestHarness::with_config(Config {
        allow_private_urls: false,
        ..Config::default()
    })
    .await;

    h.create_and_pair_device("safe-dev", "628111000666", "Safe")
        .await;

    // 1. SSRF URLs rejected with 400 INVALID_REQUEST across all outbound URL entrypoints
    for ssrf_url in [
        "http://127.0.0.1:9999/x.png",
        "http://169.254.169.254/latest/meta-data/",
    ] {
        let (st, _, b1) = h
            .request_json(
                Method::POST,
                "/devices",
                &[],
                Some(&json!({ "device_id": "ssrf-d", "webhook_url": ssrf_url })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "POST /devices {ssrf_url}: {b1}");
        assert_eq!(b1["code"], "INVALID_REQUEST");

        let (st, _, b2) = h
            .request_json(
                Method::PATCH,
                "/devices/safe-dev/webhook",
                &[],
                Some(&json!({ "webhook_url": ssrf_url })),
            )
            .await;
        assert_eq!(
            st, StatusCode::BAD_REQUEST,
            "PATCH /devices/safe-dev/webhook {ssrf_url}: {b2}"
        );
        assert_eq!(b2["code"], "INVALID_REQUEST");

        let (st, _, b3) = h
            .request_json(
                Method::POST,
                "/webhooks/test",
                &[],
                Some(&json!({ "url": ssrf_url })),
            )
            .await;
        assert_eq!(
            st, StatusCode::BAD_REQUEST,
            "POST /webhooks/test {ssrf_url}: {b3}"
        );
        assert_eq!(b3["code"], "INVALID_REQUEST");

        let (st, _, b4) = h
            .request_json(
                Method::POST,
                "/send/image",
                &[],
                Some(&json!({ "phone": "628222333444", "image_url": ssrf_url })),
            )
            .await;
        assert_eq!(
            st, StatusCode::BAD_REQUEST,
            "POST /send/image {ssrf_url}: {b4}"
        );
        assert_eq!(b4["code"], "INVALID_REQUEST");
    }

    // 2. Header injection & reserved webhook header names rejected with 400
    for (hdr_name, hdr_val) in [
        ("X-Custom", "abc\r\nInjected: 1"),
        ("Host", "evil.example.com"),
        ("X-Hub-Signature-256", "sha256=deadbeef"),
        ("X-Webhook-Custom", "spoofed"),
    ] {
        let (st, _, body) = h
            .request_json(
                Method::PATCH,
                "/devices/safe-dev/webhook",
                &[],
                Some(&json!({
                    "webhook_headers": { hdr_name: hdr_val }
                })),
            )
            .await;
        assert_eq!(
            st, StatusCode::BAD_REQUEST,
            "expected 400 for header {hdr_name}={hdr_val}: {body}"
        );
        assert_eq!(body["code"], "INVALID_REQUEST");
    }

    // 3. Invalid device_id rejected with 400 INVALID_REQUEST
    for bad_id in ["../etc", ".", "..", "foo/bar"] {
        let (st, _, b1) = h
            .request_json(
                Method::POST,
                "/devices",
                &[],
                Some(&json!({ "device_id": bad_id })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "POST /devices {bad_id}: {b1}");
        assert_eq!(b1["code"], "INVALID_REQUEST");

        let (st, _, b2) = h
            .request_json(
                Method::POST,
                "/send/message",
                &[("X-Device-Id", bad_id)],
                Some(&json!({ "phone": "628222333444", "message": "hi" })),
            )
            .await;
        assert_eq!(
            st, StatusCode::BAD_REQUEST,
            "X-Device-Id={bad_id}: {b2}"
        );
        assert_eq!(b2["code"], "INVALID_REQUEST");
    }
}
