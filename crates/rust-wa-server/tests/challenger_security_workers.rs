mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use axum::routing::get;
use base64::Engine;
use chrono::{DateTime, Utc};
use rust_wa_core::config::Config;
use rust_wa_core::db::blasts::BlastRepo;
use rust_wa_core::db::create_pool;
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::domain::{
    BlastMessageType, CreateBlastInput, CreateDeviceRequest, CreateScheduleInput,
    ScheduleRecurrence,
};
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_whatsapp::{DeviceManager, MockWhatsAppBackend};
use rust_wa_workers::{
    BlastWorker, BlastWorkerConfig, ScheduleWorker, ScheduleWorkerConfig, compute_next_occurrence,
    parse_and_render_blast_csv,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::common::{MultipartPart, TestHarness, build_multipart_body, wait_until};

#[tokio::test]
async fn target1_concurrent_idempotency_race_on_send_message() {
    let h = TestHarness::new().await;
    h.create_and_pair_device("idem-dev", "628111000900", "IdemSender")
        .await;

    let payload = json!({
        "phone": "628222000111",
        "message": "Concurrent idempotent message"
    });

    // Fire 12 concurrent identical POST /send/message requests with the same Idempotency-Key
    let mut handles = Vec::new();
    for _ in 0..12 {
        let router = h.router.clone();
        let body_bytes = serde_json::to_vec(&payload).unwrap();
        handles.push(tokio::spawn(async move {
            use tower::ServiceExt;
            let req = axum::http::Request::builder()
                .method(Method::POST)
                .uri("/send/message")
                .header("content-type", "application/json")
                .header("Idempotency-Key", "race-key-1")
                .body(Body::from(body_bytes))
                .unwrap();
            let resp = router.oneshot(req).await.unwrap();
            let status = resp.status();
            let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                .await
                .unwrap();
            let json: Value = serde_json::from_slice(&bytes).unwrap();
            (status, json)
        }));
    }

    let mut ok_ids = Vec::new();
    let mut in_flight_count = 0usize;
    for handle in handles {
        let (status, json) = handle.await.unwrap();
        if status == StatusCode::OK {
            ok_ids.push(json["results"]["message_id"].as_str().unwrap().to_string());
        } else if status == StatusCode::CONFLICT {
            assert_eq!(json["code"], "IDEMPOTENCY_IN_FLIGHT", "unexpected 409: {json}");
            in_flight_count += 1;
        } else {
            panic!("unexpected status {status}: {json}");
        }
    }

    // Must never double-send!
    let sent = h.backend.sent_messages("idem-dev").await;
    assert_eq!(
        sent.len(),
        1,
        "concurrent Idempotency-Key caused {} sends (expected 1)",
        sent.len()
    );
    assert!(!ok_ids.is_empty(), "at least one request must succeed");
    for id in &ok_ids {
        assert_eq!(id, &sent[0].message_id);
    }
    assert_eq!(ok_ids.len() + in_flight_count, 12);

    // Subsequent sequential retry after completion must replay the exact same 200 response
    let (st, _, replay) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("Idempotency-Key", "race-key-1")],
            Some(&payload),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(replay["results"]["message_id"], sent[0].message_id);
    assert_eq!(h.backend.sent_messages("idem-dev").await.len(), 1);
}

#[tokio::test]
async fn target1_idempotency_released_on_error_and_blast_idempotency_without_scheduled_at() {
    let h = TestHarness::new().await;
    // Create unpaired device first so send fails with 409 DEVICE_NOT_LOGGED_IN
    h.request_json(
        Method::POST,
        "/devices",
        &[],
        Some(&json!({ "device_id": "err-idem-dev" })),
    )
    .await;

    let payload = json!({
        "phone": "628222000111",
        "message": "Retry after error"
    });
    let (st1, _, b1) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("Idempotency-Key", "err-key-1")],
            Some(&payload),
        )
        .await;
    assert_eq!(st1, StatusCode::CONFLICT);
    assert_eq!(b1["code"], "DEVICE_NOT_LOGGED_IN");

    // Pair device and retry with the same key & payload -> must succeed (key was released on error)
    h.backend
        .simulate_qr_scan("err-idem-dev", "628111000901", "ErrIdem")
        .await
        .unwrap();
    wait_until(|| async {
        h.device_manager
            .get_device("err-idem-dev")
            .await
            .map(|d| d.is_logged_in)
            .unwrap_or(false)
    })
    .await;

    let (st2, _, b2) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("Idempotency-Key", "err-key-1")],
            Some(&payload),
        )
        .await;
    assert_eq!(st2, StatusCode::OK, "expected retry after error to succeed: {b2}");

    // Now probe POST /send/blasts with Idempotency-Key and NO scheduled_at across >1s boundary
    let csv_data = b"phone,name\n628123456789,Alice\n";
    let (ct_p, body_p) = build_multipart_body(
        "PREV",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "l.csv",
                content_type: "text/csv",
                bytes: csv_data,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}",
            },
        ],
    );
    let (st_p, _, prev_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview",
            &[(header::CONTENT_TYPE.as_str(), &ct_p)],
            Body::from(body_p),
        )
        .await;
    assert_eq!(st_p, StatusCode::OK);
    let prev: Value = serde_json::from_slice(&prev_bytes).unwrap();
    let sender_ref = prev["results"]["sender_ref"].as_str().unwrap().to_string();

    let make_blast_req = || {
        build_multipart_body(
            "BLASTIDEM",
            &[
                MultipartPart::File {
                    name: "recipients_csv",
                    filename: "l.csv",
                    content_type: "text/csv",
                    bytes: csv_data,
                },
                MultipartPart::Text {
                    name: "name",
                    value: "Idem Blast",
                },
                MultipartPart::Text {
                    name: "message_type",
                    value: "text",
                },
                MultipartPart::Text {
                    name: "template",
                    value: "Hi {{name}}",
                },
                MultipartPart::Text {
                    name: "interval_seconds",
                    value: "2",
                },
                MultipartPart::Text {
                    name: "sender_ref",
                    value: &sender_ref,
                },
            ],
        )
    };

    let (ct1, body1) = make_blast_req();
    let (st_b1, _, b1_bytes) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[
                (header::CONTENT_TYPE.as_str(), &ct1),
                ("Idempotency-Key", "blast-idem-1"),
            ],
            Body::from(body1),
        )
        .await;
    assert_eq!(st_b1, StatusCode::OK);
    let b1_json: Value = serde_json::from_slice(&b1_bytes).unwrap();

    // Sleep >1s so now_rfc3339() advances by >= 1s, then retry identical request
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let (ct2, body2) = make_blast_req();
    let (st_b2, _, b2_bytes) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[
                (header::CONTENT_TYPE.as_str(), &ct2),
                ("Idempotency-Key", "blast-idem-1"),
            ],
            Body::from(body2),
        )
        .await;
    let b2_json: Value = serde_json::from_slice(&b2_bytes).unwrap();
    assert_eq!(
        st_b2,
        StatusCode::OK,
        "BUG: identical POST /send/blasts retry without scheduled_at failed idempotency replay: {b2_json}"
    );
    assert_eq!(b2_json["results"]["id"], b1_json["results"]["id"]);
}

#[tokio::test]
async fn target1_payload_size_limits_enforced_across_multipart_json_and_remote_url() {
    let h = TestHarness::with_config(Config {
        max_file_size: 1024,
        allow_private_urls: true,
        ..Config::default()
    })
    .await;
    h.create_and_pair_device("lim-dev", "628111000902", "Lim")
        .await;

    // 1. Multipart image > max_file_size (1025 bytes) -> 413 PAYLOAD_TOO_LARGE
    let oversized = vec![b'A'; 1025];
    let (ct, body) = build_multipart_body(
        "LIM1",
        &[
            MultipartPart::Text {
                name: "phone",
                value: "628222000111",
            },
            MultipartPart::File {
                name: "image",
                filename: "big.png",
                content_type: "image/png",
                bytes: &oversized,
            },
        ],
    );
    let (st, _, resp_bytes) = h
        .request(
            Method::POST,
            "/send/image",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    let resp: Value = serde_json::from_slice(&resp_bytes).unwrap();
    assert_eq!(resp["code"], "PAYLOAD_TOO_LARGE");

    // 2. JSON content_base64 decoded > max_file_size -> 413 PAYLOAD_TOO_LARGE
    let b64_big = base64::engine::general_purpose::STANDARD.encode(&oversized);
    let (st, _, resp) = h
        .request_json(
            Method::POST,
            "/send/image",
            &[],
            Some(&json!({
                "phone": "628222000111",
                "content_base64": b64_big
            })),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(resp["code"], "PAYLOAD_TOO_LARGE");

    // 3. Remote media URL returning > max_file_size (with Content-Length and chunked without Content-Length) -> 413 PAYLOAD_TOO_LARGE
    let app = Router::new().route(
        "/big-len",
        get(|| async { ([("content-type", "image/png")], vec![b'X'; 1025]) }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    // Raw TCP chunked listener without Content-Length
    let chunked_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let chunked_addr = chunked_listener.local_addr().unwrap();
    let (chunked_tx, mut chunked_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        loop {
            tokio::select! {
                _ = &mut chunked_rx => break,
                accepted = chunked_listener.accept() => {
                    let Ok((mut sock, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut buf = [0u8; 1024];
                        let _ = sock.read(&mut buf).await;
                        let part = "Y".repeat(600);
                        let chunk_hex = format!("{:x}", part.len());
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nTransfer-Encoding: chunked\r\n\r\n{chunk_hex}\r\n{part}\r\n{chunk_hex}\r\n{part}\r\n0\r\n\r\n"
                        );
                        let _ = sock.write_all(resp.as_bytes()).await;
                    });
                }
            }
        }
    });

    for url in [
        format!("http://{addr}/big-len"),
        format!("http://{chunked_addr}/big-chunked"),
    ] {
        let (st, _, resp) = h
            .request_json(
                Method::POST,
                "/send/image",
                &[],
                Some(&json!({
                    "phone": "628222000111",
                    "image_url": url
                })),
            )
            .await;
        assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE, "url {url}: {resp}");
        assert_eq!(resp["code"], "PAYLOAD_TOO_LARGE");
    }
    let _ = tx.send(());
    let _ = chunked_tx.send(());

    // 3b. JSON POST /send/message > max_file_size -> 413
    let big_msg = "M".repeat(1200);
    let (st, _, _) = h
        .request(
            Method::POST,
            "/send/message",
            &[(header::CONTENT_TYPE.as_str(), "application/json")],
            Body::from(serde_json::to_vec(&json!({ "phone": "628222000111", "message": big_msg })).unwrap()),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // 4. POST /user/avatar and POST /group/photo > max_file_size -> 413
    let (ct, body) = build_multipart_body(
        "AVBIG",
        &[MultipartPart::File {
            name: "avatar",
            filename: "av.png",
            content_type: "image/png",
            bytes: &oversized,
        }],
    );
    let (st, _, _) = h
        .request(
            Method::POST,
            "/user/avatar",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    let (ct, body) = build_multipart_body(
        "GRPBIG",
        &[
            MultipartPart::Text {
                name: "group_id",
                value: "123456@g.us",
            },
            MultipartPart::File {
                name: "photo",
                filename: "g.png",
                content_type: "image/png",
                bytes: &oversized,
            },
        ],
    );
    let (st, _, _) = h
        .request(
            Method::POST,
            "/group/photo",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);

    // 5. POST /send/blasts with oversized CSV -> 413
    let mut big_csv = b"phone\n".to_vec();
    big_csv.resize(1025, b'1');
    let (ct, body) = build_multipart_body(
        "CSVBIG",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "big.csv",
                content_type: "text/csv",
                bytes: &big_csv,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "hi",
            },
        ],
    );
    let (st, _, _) = h
        .request(
            Method::POST,
            "/send/blasts/preview",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn target2_ssrf_ipv4_mapped_ipv6_redirect_and_mixed_case_webhook_headers() {
    // 1. Direct SSRF URL probes (IPv4-mapped IPv6, IPv4-compatible, 6to4, octal/decimal, localhost variants)
    for blocked in [
        "http://[::ffff:127.0.0.1]:8080/hook",
        "http://[::ffff:169.254.169.254]/latest/meta-data/",
        "http://[::ffff:10.0.0.1]/hook",
        "http://[::ffff:192.168.1.1]/hook",
        "http://[::ffff:0.0.0.0]/hook",
        "http://[0:0:0:0:0:ffff:7f00:1]/hook",
        "http://[::127.0.0.1]/hook",
        "http://[2002:7f00:0001::]/hook",
        "http://[::1]:8080/hook",
        "http://[::]/hook",
        "http://0177.0.0.1/hook",
        "http://2130706433/hook",
        "http://localhost./hook",
        "http://sub.localhost/hook",
        "http://metadata.google.internal/computeMetadata/v1/",
        "http://user:pass@example.com/hook",
        "file:///etc/passwd",
        "ftp://example.com/x",
    ] {
        let res = validate_outbound_url(blocked, false).await;
        assert!(
            res.is_err(),
            "SSRF policy must block '{blocked}', but it succeeded: {res:?}"
        );
    }

    // Also probe via HTTP endpoints with allow_private_urls = false
    let h_strict = TestHarness::with_config(Config {
        allow_private_urls: false,
        ..Config::default()
    })
    .await;
    h_strict
        .create_and_pair_device("ssrf-dev", "628111000903", "Ssrf")
        .await;

    for url in [
        "http://[::ffff:127.0.0.1]:8080/hook",
        "http://[::ffff:169.254.169.254]/latest/meta-data/",
    ] {
        let (st, _, body) = h_strict
            .request_json(
                Method::PATCH,
                "/devices/ssrf-dev/webhook",
                &[],
                Some(&json!({ "webhook_url": url })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "PATCH webhook {url}: {body}");
        assert_eq!(body["code"], "INVALID_REQUEST");

        let (st, _, body) = h_strict
            .request_json(
                Method::POST,
                "/send/image",
                &[],
                Some(&json!({ "phone": "628222000111", "image_url": url })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "POST /send/image {url}: {body}");
        assert_eq!(body["code"], "INVALID_REQUEST");
    }

    // 2. Mixed-case & CRLF/NUL custom webhook_headers probes
    for (name, val) in [
        ("X-Webhook-Custom", "1"),
        ("x-webhook-custom", "1"),
        ("X-wEbHoOk-SiGnAtUrE-256", "spoof"),
        ("x-hub-signature-256", "sha256=spoof"),
        ("X-HuB-sIgNaTuRe-256", "sha256=spoof"),
        ("hOsT", "evil.com"),
        ("cOnTeNt-LeNgTh", "999"),
        ("CoNtEnT-tYpE", "text/plain"),
        ("tRaNsFeR-eNcOdInG", "chunked"),
        ("cOnNeCtIoN", "close"),
        ("X-Valid", "ok\r\nX-Injected: bad"),
        ("X-Valid", "ok\0bad"),
        ("X-Bad\r\nName", "ok"),
    ] {
        let (st, _, body) = h_strict
            .request_json(
                Method::PATCH,
                "/devices/ssrf-dev/webhook",
                &[],
                Some(&json!({ "webhook_headers": { name: val } })),
            )
            .await;
        assert_eq!(
            st,
            StatusCode::BAD_REQUEST,
            "expected 400 for reserved/injected header {name:?}={val:?}: {body}"
        );
        assert_eq!(body["code"], "INVALID_REQUEST");
    }

    // 3. Redirect bypass probe (302 Location: http://169.254.169.254/... and local canary target)
    let h = TestHarness::new().await;
    h.create_and_pair_device("redir-dev", "628111000904", "Redir")
        .await;

    let canary_hits = Arc::new(AtomicUsize::new(0));
    let canary_hits_clone = Arc::clone(&canary_hits);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let canary_url = format!("http://{addr}/canary");
    let canary_url_for_hook = canary_url.clone();

    let app = Router::new()
        .route(
            "/redir-meta",
            get(|| async {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, "http://169.254.169.254/latest/meta-data/")],
                    "",
                )
            })
            .post(|| async {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, "http://169.254.169.254/latest/meta-data/")],
                    "",
                )
            }),
        )
        .route(
            "/redir-canary",
            get(move || {
                let target = canary_url.clone();
                async move { (StatusCode::FOUND, [(header::LOCATION, target)], "") }
            })
            .post(move || {
                let target = canary_url_for_hook.clone();
                async move { (StatusCode::FOUND, [(header::LOCATION, target)], "") }
            }),
        )
        .route(
            "/canary",
            get(move || {
                let hits = Arc::clone(&canary_hits_clone);
                async move {
                    hits.fetch_add(1, Ordering::SeqCst);
                    (StatusCode::OK, "secret")
                }
            })
            .post({
                let hits = Arc::clone(&canary_hits);
                move || {
                    let hits = Arc::clone(&hits);
                    async move {
                        hits.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }
            }),
        );

    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    // Media fetch must NOT follow 302 to metadata or canary
    for path in ["/redir-meta", "/redir-canary"] {
        let (st, _, body) = h
            .request_json(
                Method::POST,
                "/send/image",
                &[],
                Some(&json!({
                    "phone": "628222000111",
                    "image_url": format!("http://{addr}{path}")
                })),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "302 on {path} must fail: {body}");
        assert_eq!(canary_hits.load(Ordering::SeqCst), 0, "redirect was followed on media fetch!");
    }

    // Webhook test must NOT follow 302 and must mark delivery failed with http_status = 302
    for path in ["/redir-meta", "/redir-canary"] {
        let (st, _, res) = h
            .request_json(
                Method::POST,
                "/webhooks/test?device_id=redir-dev",
                &[],
                Some(&json!({ "url": format!("http://{addr}{path}") })),
            )
            .await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(res["results"]["status"], "failed");
        assert_eq!(res["results"]["http_status"], 302);
        assert_eq!(canary_hits.load(Ordering::SeqCst), 0, "redirect was followed on webhook!");
    }

    let _ = tx.send(());
}

#[tokio::test]
async fn target3_concurrent_blasts_shared_account_csv_edge_cases_and_dst_recovery() {
    let h = TestHarness::new().await;

    // Pair two slots to the SAME WhatsApp JID
    h.create_and_pair_device("slot-a", "628888777666", "SharedA")
        .await;
    h.create_and_pair_device("slot-b", "628888777666", "SharedB")
        .await;

    // 1. CSV edge cases: BOM + CRLF + duplicate phones normalizing to same JID
    let csv_bom_crlf = b"\xef\xbb\xbfPHONE,name\r\n+62 812-345-6789,Alice\r\n628123456789@c.us,Alice2\r\n628123456789@s.whatsapp.net,Alice3\r\n628999888777,Bob\r\n";
    let (ct, body) = build_multipart_body(
        "BOMPREV",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "bom.csv",
                content_type: "text/csv",
                bytes: csv_bom_crlf,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}",
            },
        ],
    );
    let (st, _, prev_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview?device_id=slot-a",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let prev_a: Value = serde_json::from_slice(&prev_bytes).unwrap();
    assert_eq!(prev_a["results"]["total_recipients"], 2);
    assert_eq!(prev_a["results"]["skipped_duplicates"], 2);
    let sender_ref_a = prev_a["results"]["sender_ref"].as_str().unwrap().to_string();

    // Missing template var, NUL byte -> 400
    for (csv_bad, tmpl) in [
        (&b"phone,name\n62811111,Alice\n"[..], "Hi {{missing}}"),
        (&b"phone,name\n62811111,A\0B\n"[..], "Hi {{name}}"),
    ] {
        let (ct, body) = build_multipart_body(
            "BADCSV",
            &[
                MultipartPart::File {
                    name: "recipients_csv",
                    filename: "bad.csv",
                    content_type: "text/csv",
                    bytes: csv_bad,
                },
                MultipartPart::Text {
                    name: "message_type",
                    value: "text",
                },
                MultipartPart::Text {
                    name: "template",
                    value: tmpl,
                },
            ],
        );
        let (st, _, err_bytes) = h
            .request(
                Method::POST,
                "/send/blasts/preview?device_id=slot-a",
                &[(header::CONTENT_TYPE.as_str(), &ct)],
                Body::from(body),
            )
            .await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        let err_json: Value = serde_json::from_slice(&err_bytes).unwrap();
        assert_eq!(err_json["code"], "INVALID_REQUEST");
    }

    // Preview on slot-b to get sender_ref_b
    let csv_b = b"phone,name\r\n628777666555,Carol\r\n";
    let (ct, body) = build_multipart_body(
        "PREVB",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "b.csv",
                content_type: "text/csv",
                bytes: csv_b,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hey {{name}}",
            },
        ],
    );
    let (st, _, prev_b_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview?device_id=slot-b",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let prev_b: Value = serde_json::from_slice(&prev_b_bytes).unwrap();
    let sender_ref_b = prev_b["results"]["sender_ref"].as_str().unwrap().to_string();

    // Create blasts on both slot-a and slot-b sharing one WhatsApp JID
    let (ct, body) = build_multipart_body(
        "CREA",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "a.csv",
                content_type: "text/csv",
                bytes: csv_bom_crlf,
            },
            MultipartPart::Text {
                name: "name",
                value: "Blast A",
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}",
            },
            MultipartPart::Text {
                name: "interval_seconds",
                value: "2",
            },
            MultipartPart::Text {
                name: "sender_ref",
                value: &sender_ref_a,
            },
        ],
    );
    let (st, _, ba_bytes) = h
        .request(
            Method::POST,
            "/send/blasts?device_id=slot-a",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let ba: Value = serde_json::from_slice(&ba_bytes).unwrap();
    assert_eq!(ba["results"]["account"], "628888777666@s.whatsapp.net");

    let (ct, body) = build_multipart_body(
        "CREB",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "b.csv",
                content_type: "text/csv",
                bytes: csv_b,
            },
            MultipartPart::Text {
                name: "name",
                value: "Blast B",
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hey {{name}}",
            },
            MultipartPart::Text {
                name: "interval_seconds",
                value: "2",
            },
            MultipartPart::Text {
                name: "sender_ref",
                value: &sender_ref_b,
            },
        ],
    );
    let (st, _, bb_bytes) = h
        .request(
            Method::POST,
            "/send/blasts?device_id=slot-b",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let bb: Value = serde_json::from_slice(&bb_bytes).unwrap();
    assert_eq!(bb["results"]["account"], "628888777666@s.whatsapp.net");

    // Probe concurrent step() calls on shared account: at most 1 recipient sent across both slots!
    let mut step_handles = Vec::new();
    for _ in 0..6 {
        let w = h.blast_worker.clone();
        step_handles.push(tokio::spawn(async move { w.step().await }));
    }
    let mut true_count = 0usize;
    for handle in step_handles {
        match handle.await.unwrap() {
            Ok(true) => true_count += 1,
            Ok(false) => {}
            Err(e) => panic!("concurrent BlastWorker::step failed with error: {e}"),
        }
    }
    assert_eq!(
        true_count, 1,
        "concurrent step() on shared account sent {true_count} messages instead of 1"
    );
    let total_sent =
        h.backend.sent_messages("slot-a").await.len() + h.backend.sent_messages("slot-b").await.len();
    assert_eq!(total_sent, 1);

    // Immediate next step must be blocked by shared account cooldown
    assert!(!h.blast_worker.step().await.unwrap());

    // 2. Schedule DST & Feb 29 -> non-leap Feb 28 clamping through HTTP API & worker
    let (st, _, gap_sched) = h
        .request_json(
            Method::POST,
            "/send/message?device_id=slot-a",
            &[],
            Some(&json!({
                "phone": "628222000111",
                "message": "DST gap",
                "scheduled_at": "2026-03-08T02:30:00",
                "timezone": "America/New_York"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(gap_sched["results"]["next_run_at"], "2026-03-08T07:00:00Z");

    let (st, _, fold_sched) = h
        .request_json(
            Method::POST,
            "/send/message?device_id=slot-a",
            &[],
            Some(&json!({
                "phone": "628222000111",
                "message": "DST fold",
                "scheduled_at": "2026-11-01T01:30:00",
                "timezone": "America/New_York"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(fold_sched["results"]["next_run_at"], "2026-11-01T05:30:00Z");

    // Feb 29 (leap year 2024) -> non-leap Feb 28 (2025)
    let jan29_2025: DateTime<Utc> = "2025-01-29T10:00:00Z".parse().unwrap();
    let feb_2025 = compute_next_occurrence(
        jan29_2025,
        "UTC",
        ScheduleRecurrence::Monthly,
        &[],
        Some(29),
        None,
        None,
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(feb_2025.to_rfc3339(), "2025-02-28T10:00:00+00:00");

    // Monthly schedule created on Feb 29 WITHOUT explicit day_of_month via HTTP API
    // must preserve day 29 into March 2025 rather than permanently drifting to day 28!
    let (st, _, leap_sched) = h
        .request_json(
            Method::POST,
            "/send/message?device_id=slot-a",
            &[],
            Some(&json!({
                "phone": "628222000111",
                "message": "Leap monthly",
                "scheduled_at": "2024-02-29T10:00:00",
                "timezone": "UTC",
                "recurrence": "monthly"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let leap_id = leap_sched["results"]["schedule_id"].as_str().unwrap();
    // Simulate advancing from 2025-01-29 -> 2025-02-28 -> 2025-03-29
    sqlx::query("UPDATE scheduled_sends SET next_run_at = '2025-01-29T10:00:00Z' WHERE id = ?")
        .bind(leap_id)
        .execute(&h.pool)
        .await
        .unwrap();
    // Clear account cooldown from the earlier blast step so the Jan/Feb 2025 recurrence steps run immediately
    sqlx::query("DELETE FROM blast_cooldowns")
        .execute(&h.pool)
        .await
        .unwrap();
    // Execute Jan 2025 occurrence -> next_run_at becomes 2025-02-28
    assert!(h.schedule_worker.step().await.unwrap());
    let rec_feb = ScheduleRepo::get(&h.pool, "slot-a", leap_id).await.unwrap();
    assert_eq!(rec_feb.next_run_at, "2025-02-28T10:00:00Z");
    sqlx::query("DELETE FROM blast_cooldowns")
        .execute(&h.pool)
        .await
        .unwrap();
    // Execute Feb 2025 occurrence -> next_run_at should restore to 2025-03-29 (not drift to 28)
    assert!(h.schedule_worker.step().await.unwrap());
    let rec_mar = ScheduleRepo::get(&h.pool, "slot-a", leap_id).await.unwrap();
    assert_eq!(
        rec_mar.next_run_at, "2025-03-29T10:00:00Z",
        "BUG: monthly schedule created on Feb 29 without explicit day_of_month drifted to {}",
        rec_mar.next_run_at
    );
}

#[tokio::test]
async fn target4_device_delete_and_logout_under_active_load() {
    let h = TestHarness::new().await;
    h.create_and_pair_device("slot-1", "628555000111", "One")
        .await;
    h.create_and_pair_device("slot-2", "628555000111", "Two")
        .await;

    // Create a blast on slot-1 with 3 recipients
    let csv1 = b"phone,name\n62810000001,A\n62810000002,B\n62810000003,C\n";
    let (ct, body) = build_multipart_body(
        "P1",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "1.csv",
                content_type: "text/csv",
                bytes: csv1,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}",
            },
        ],
    );
    let (st, _, prev1_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview?device_id=slot-1",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let prev1: Value = serde_json::from_slice(&prev1_bytes).unwrap();
    let ref1 = prev1["results"]["sender_ref"].as_str().unwrap().to_string();

    let (ct, body) = build_multipart_body(
        "B1",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "1.csv",
                content_type: "text/csv",
                bytes: csv1,
            },
            MultipartPart::Text {
                name: "name",
                value: "Load Blast 1",
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}",
            },
            MultipartPart::Text {
                name: "interval_seconds",
                value: "2",
            },
            MultipartPart::Text {
                name: "sender_ref",
                value: &ref1,
            },
        ],
    );
    let (st, _, b1_bytes) = h
        .request(
            Method::POST,
            "/send/blasts?device_id=slot-1",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let b1: Value = serde_json::from_slice(&b1_bytes).unwrap();
    let b1_id = b1["results"]["id"].as_str().unwrap().to_string();

    // Create a due schedule on slot-1
    let (st, _, s1) = h
        .request_json(
            Method::POST,
            "/send/message?device_id=slot-1",
            &[],
            Some(&json!({
                "phone": "62810000009",
                "message": "Scheduled on slot-1",
                "scheduled_at": "2020-01-01T00:00:00",
                "timezone": "UTC"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let s1_id = s1["results"]["schedule_id"].as_str().unwrap().to_string();

    // Claim row 1 of b1 so b1 has sending = 1 (simulating active in-flight send when logout/delete hits)
    let claimed = BlastRepo::claim_next_due(&h.pool, "2099-01-01T00:00:00Z")
        .await
        .unwrap()
        .expect("claimed b1");
    assert_eq!(claimed.blast.id, b1_id);
    assert_eq!(claimed.blast.sending, 1);

    // Also create a queued blast on slot-2 sharing the same account
    let csv2 = b"phone,name\n62820000001,Z\n";
    let (ct, body) = build_multipart_body(
        "P2",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "2.csv",
                content_type: "text/csv",
                bytes: csv2,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Yo {{name}}",
            },
        ],
    );
    let (st, _, prev2_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview?device_id=slot-2",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let prev2: Value = serde_json::from_slice(&prev2_bytes).unwrap();
    let ref2 = prev2["results"]["sender_ref"].as_str().unwrap().to_string();

    let (ct, body) = build_multipart_body(
        "B2",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "2.csv",
                content_type: "text/csv",
                bytes: csv2,
            },
            MultipartPart::Text {
                name: "name",
                value: "Load Blast 2",
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Yo {{name}}",
            },
            MultipartPart::Text {
                name: "interval_seconds",
                value: "2",
            },
            MultipartPart::Text {
                name: "sender_ref",
                value: &ref2,
            },
        ],
    );
    let (st, _, b2_bytes) = h
        .request(
            Method::POST,
            "/send/blasts?device_id=slot-2",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let b2: Value = serde_json::from_slice(&b2_bytes).unwrap();
    let b2_id = b2["results"]["id"].as_str().unwrap().to_string();

    // Logout slot-1 while b1 has sending=1 & pending=2 and s1 is pending
    let (st, _, _) = h
        .request_json(Method::POST, "/devices/slot-1/logout", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);

    let b1_after_logout = BlastRepo::get(&h.pool, "slot-1", &b1_id).await.unwrap();
    assert_eq!(b1_after_logout.status, "cancelled");
    assert_eq!(b1_after_logout.pending, 0);
    let s1_after_logout = ScheduleRepo::get(&h.pool, "slot-1", &s1_id).await.unwrap();
    assert_eq!(s1_after_logout.status, "cancelled");

    // Delete slot-1
    let (st, _, _) = h
        .request_json(Method::DELETE, "/devices/slot-1", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);

    // Check whether slot-2's blast on the shared account is still blocked by slot-1's orphaned sending=1
    let b2_step = h.blast_worker.step().await.unwrap();
    assert!(
        b2_step,
        "BUG: cancelling/deleting slot-1 with sending=1 left idx_blasts_sending locked and starved slot-2 blast {b2_id}"
    );
    let b2_after = BlastRepo::get(&h.pool, "slot-2", &b2_id).await.unwrap();
    assert_eq!(b2_after.status, "completed");
}

#[tokio::test]
async fn target3_file_wal_pool_concurrent_claim_and_startup_recovery() {
    let tmp_dir = std::env::temp_dir().join(format!("rust-wa-wal-probe-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let db_path = tmp_dir.join("test.db");
    let pool = create_pool(db_path.to_str().unwrap()).await.unwrap();
    let cfg = Arc::new(Config {
        storage_dir: tmp_dir.join("storage"),
        allow_private_urls: true,
        ..Config::default()
    });
    let backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), backend.clone());

    for id in ["w1", "w2"] {
        mgr.create_device(CreateDeviceRequest {
            device_id: Some(id.to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
        backend
            .simulate_qr_scan(id, "628777888999", "WalShared")
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;

    let csv1 = parse_and_render_blast_csv(b"phone\n6281110001\n6281110002\n", "m1").unwrap();
    let csv2 = parse_and_render_blast_csv(b"phone\n6281110003\n", "m2").unwrap();

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "wb1".to_string(),
            device_id: "w1".to_string(),
            account: "628777888999@s.whatsapp.net".to_string(),
            name: "WB1".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: String::new(),
            request_hash: "h1".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: csv1.recipients,
        },
    )
    .await
    .unwrap();

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "wb2".to_string(),
            device_id: "w2".to_string(),
            account: "628777888999@s.whatsapp.net".to_string(),
            name: "WB2".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: String::new(),
            request_hash: "h2".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: csv2.recipients,
        },
    )
    .await
    .unwrap();

    // Concurrent BlastWorker::step() on 8-connection WAL pool
    let worker = BlastWorker::with_config(
        pool.clone(),
        cfg.clone(),
        mgr.clone(),
        BlastWorkerConfig {
            poll_interval: Duration::from_millis(50),
            enable_jitter: false,
        },
    );
    let mut handles = Vec::new();
    for _ in 0..8 {
        let w = worker.clone();
        handles.push(tokio::spawn(async move { w.step().await }));
    }
    let mut sent_ok = 0usize;
    let mut errors = Vec::new();
    for h in handles {
        match h.await.unwrap() {
            Ok(true) => sent_ok += 1,
            Ok(false) => {}
            Err(e) => errors.push(e.to_string()),
        }
    }
    assert!(
        errors.is_empty(),
        "BUG: 8-connection WAL pool concurrent BlastWorker::step returned errors: {errors:?}"
    );
    assert_eq!(sent_ok, 1);

    mgr.shutdown_all().await;
    drop(pool);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn target3_file_wal_pool_concurrent_schedule_claim() {
    let tmp_dir = std::env::temp_dir().join(format!("rust-wa-wal-sched-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let db_path = tmp_dir.join("test.db");
    let pool = create_pool(db_path.to_str().unwrap()).await.unwrap();
    let cfg = Arc::new(Config {
        storage_dir: tmp_dir.join("storage"),
        allow_private_urls: true,
        ..Config::default()
    });
    let backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), backend.clone());

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("w1".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    backend
        .simulate_qr_scan("w1", "628777888999", "WalShared")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    // Concurrent ScheduleWorker::step() on 8-connection WAL pool
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "ws1".to_string(),
            device_id: "w1".to_string(),
            account: "628777888999@s.whatsapp.net".to_string(),
            recipient: "6281110009@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"wal sched"}"#.to_string(),
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    let sched_worker = ScheduleWorker::with_config(
        pool.clone(),
        cfg,
        mgr.clone(),
        ScheduleWorkerConfig {
            poll_interval: Duration::from_millis(50),
            retry_backoff_secs: 0,
        },
    );
    let mut s_handles = Vec::new();
    for _ in 0..8 {
        let sw = sched_worker.clone();
        s_handles.push(tokio::spawn(async move { sw.step().await }));
    }
    let mut s_ok = 0usize;
    let mut s_errs = Vec::new();
    for h in s_handles {
        match h.await.unwrap() {
            Ok(true) => s_ok += 1,
            Ok(false) => {}
            Err(e) => s_errs.push(e.to_string()),
        }
    }
    assert!(
        s_errs.is_empty(),
        "BUG: 8-connection WAL pool concurrent ScheduleWorker::step returned errors: {s_errs:?}"
    );
    assert_eq!(s_ok, 1);

    mgr.shutdown_all().await;
    drop(pool);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[tokio::test]
async fn startup_recovery_recovers_orphaned_sending_blast_and_running_schedule() {
    let tmp_dir =
        std::env::temp_dir().join(format!("rust-wa-crash-recovery-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp_dir).unwrap();
    let db_path = tmp_dir.join("recovery.db");
    let pool = create_pool(db_path.to_str().unwrap()).await.unwrap();
    let cfg = Arc::new(Config {
        storage_dir: tmp_dir.join("storage"),
        allow_private_urls: true,
        ..Config::default()
    });
    let backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), backend.clone());
    mgr.create_device(CreateDeviceRequest {
        device_id: Some("rec-dev".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    backend
        .simulate_qr_scan("rec-dev", "628777000111", "RecUser")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let csv = parse_and_render_blast_csv(
        b"phone\n6281110001\n6281110002\n",
        "recovered blast",
    )
    .unwrap();
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "rec-blast".to_string(),
            device_id: "rec-dev".to_string(),
            account: "628777000111@s.whatsapp.net".to_string(),
            name: "RecBlast".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: String::new(),
            request_hash: "rec-hash".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: csv.recipients,
        },
    )
    .await
    .unwrap();
    // Claim row 1 so blast has sending = 1 and row 1 is 'sending' (simulating mid-send crash)
    let claimed = BlastRepo::claim_next_due(&pool, "2099-01-01T00:00:00Z")
        .await
        .unwrap()
        .expect("claim row 1");
    assert_eq!(claimed.blast.sending, 1);

    // Create a schedule and force it into 'running' with a pending_message_id (mid-send crash)
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "rec-sched".to_string(),
            device_id: "rec-dev".to_string(),
            account: "628777000111@s.whatsapp.net".to_string(),
            recipient: "6282220001@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"recovered sched"}"#.to_string(),
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE scheduled_sends SET status = 'running', pending_message_id = 'CRASH-MSG-1' WHERE id = 'rec-sched'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let blast_worker = BlastWorker::with_config(
        pool.clone(),
        cfg.clone(),
        mgr.clone(),
        BlastWorkerConfig {
            poll_interval: Duration::from_millis(50),
            enable_jitter: false,
        },
    );
    let sched_worker = ScheduleWorker::with_config(
        pool.clone(),
        cfg,
        mgr.clone(),
        ScheduleWorkerConfig {
            poll_interval: Duration::from_millis(50),
            retry_backoff_secs: 0,
        },
    );

    assert_eq!(blast_worker.recover_on_startup().await.unwrap(), 1);
    assert_eq!(sched_worker.recover_on_startup().await.unwrap(), 1);

    let b_rec = BlastRepo::get(&pool, "rec-dev", "rec-blast").await.unwrap();
    assert_eq!(b_rec.sending, 0);
    assert_eq!(b_rec.unknown, 1);
    assert_eq!(b_rec.pending, 1);
    assert_eq!(b_rec.status, "running");

    let s_rec = ScheduleRepo::get(&pool, "rec-dev", "rec-sched").await.unwrap();
    assert_eq!(s_rec.status, "pending");
    assert_eq!(s_rec.pending_message_id, "CRASH-MSG-1");

    // Both recovered items now execute cleanly
    assert!(blast_worker.step().await.unwrap());
    sqlx::query("DELETE FROM blast_cooldowns").execute(&pool).await.unwrap();
    assert!(sched_worker.step().await.unwrap());

    let b_done = BlastRepo::get(&pool, "rec-dev", "rec-blast").await.unwrap();
    assert_eq!(b_done.status, "completed");
    assert_eq!(b_done.sent, 1);
    assert_eq!(b_done.unknown, 1);

    let s_done = ScheduleRepo::get(&pool, "rec-dev", "rec-sched").await.unwrap();
    assert_eq!(s_done.status, "completed");

    let sent = backend.sent_messages("rec-dev").await;
    assert!(sent.iter().any(|m| m.message_id == "CRASH-MSG-1"));

    mgr.shutdown_all().await;
    drop(pool);
    let _ = std::fs::remove_dir_all(&tmp_dir);
}
