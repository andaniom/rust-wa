use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use rust_wa_core::config::Config;
use rust_wa_core::db::create_in_memory_pool;
use rust_wa_core::db::devices::{CreateDeviceParams, DeviceRepo};
use rust_wa_core::db::webhooks::{MAX_WEBHOOK_RESPONSE_BODY_BYTES, WebhookRepo};
use rust_wa_core::domain::{
    BackendEvent, CreateWebhookDeliveryInput, MessageEventPayload, WebhookDeliveryFilter,
    WebhookEnvelope, WebhookTestRequest,
};
use rust_wa_core::error::AppError;
use rust_wa_workers::{
    WebhookDispatcher, WebhookDispatcherConfig, compute_retry_backoff, should_dispatch_event,
    verify_hub_signature, verify_webhook_signature,
};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, Notify};

#[derive(Clone)]
struct CapturedRequest {
    headers: HeaderMap,
    body: Vec<u8>,
}

#[derive(Clone)]
struct MockReceiverState {
    requests: Arc<Mutex<Vec<CapturedRequest>>>,
    attempt_counter: Arc<AtomicUsize>,
    fail_until_attempt: usize,
    fail_status: StatusCode,
    response_body: String,
}

async fn mock_webhook_handler(
    State(state): State<MockReceiverState>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    let idx = state.attempt_counter.fetch_add(1, Ordering::SeqCst) + 1;
    state.requests.lock().await.push(CapturedRequest {
        headers,
        body: body.to_vec(),
    });
    if idx <= state.fail_until_attempt {
        (state.fail_status, state.response_body.clone())
    } else {
        (StatusCode::OK, "{\"ok\":true}".to_string())
    }
}

async fn start_mock_receiver(
    fail_until_attempt: usize,
    fail_status: StatusCode,
    response_body: String,
) -> (String, MockReceiverState, tokio::task::JoinHandle<()>) {
    let state = MockReceiverState {
        requests: Arc::new(Mutex::new(Vec::new())),
        attempt_counter: Arc::new(AtomicUsize::new(0)),
        fail_until_attempt,
        fail_status,
        response_body,
    };
    let app = Router::new()
        .route("/hook", post(mock_webhook_handler))
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    (format!("http://{addr}/hook"), state, handle)
}

fn sample_message_event(device_id: &str, chat_id: &str, from: &str, body: &str) -> BackendEvent {
    BackendEvent::Message(Box::new(MessageEventPayload {
        device_id: device_id.to_string(),
        device_jid: "628987654321@s.whatsapp.net".to_string(),
        timestamp: "2026-12-15T12:30:00Z".to_string(),
        id: "MSG-100".to_string(),
        chat_id: chat_id.to_string(),
        from: from.to_string(),
        from_name: "Alice".to_string(),
        is_from_me: false,
        body: body.to_string(),
        media_type: String::new(),
        filename: String::new(),
        mime_type: String::new(),
        url: String::new(),
        direct_path: String::new(),
        media_key: None,
        file_sha256: None,
        file_enc_sha256: None,
        file_length: 0,
        context_metadata: serde_json::Value::Null,
    }))
}

#[tokio::test]
async fn webhook_payload_and_dual_hmac_verification_with_mock_receiver() {
    let pool = create_in_memory_pool().await.unwrap();
    let (url, state, server_handle) =
        start_mock_receiver(0, StatusCode::OK, String::new()).await;

    DeviceRepo::create(
        &pool,
        CreateDeviceParams {
            device_id: "dev-1".to_string(),
            display_name: "Device One".to_string(),
            webhook_url: Some(url.clone()),
            webhook_secret: "my-top-secret".to_string(),
            webhook_events: "[]".to_string(),
            webhook_headers: r#"{"X-Custom-Token":"tok-42"}"#.to_string(),
            webhook_insecure_skip_verify: false,
        },
    )
    .await
    .unwrap();

    let cfg = Arc::new(Config {
        allow_private_urls: true,
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::new(pool.clone(), cfg);

    let event = sample_message_event(
        "dev-1",
        "628123456789@s.whatsapp.net",
        "628123456789@s.whatsapp.net",
        "Hello from test!",
    );
    let enqueued = dispatcher.handle_event(&event).await.unwrap();
    assert_eq!(enqueued.len(), 1);
    let delivery_id = enqueued[0].id.clone();

    // Wait for async spawned delivery
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let rec = WebhookRepo::get(&pool, &delivery_id).await.unwrap();
            if rec.status == "delivered" {
                break rec;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("webhook delivery did not finish in time");

    let captured = state.requests.lock().await;
    assert_eq!(captured.len(), 1);
    let req = &captured[0];

    assert_eq!(
        req.headers
            .get("x-webhook-request-id")
            .unwrap()
            .to_str()
            .unwrap(),
        delivery_id
    );
    assert_eq!(
        req.headers
            .get("x-webhook-attempt")
            .unwrap()
            .to_str()
            .unwrap(),
        "1"
    );
    assert_eq!(
        req.headers
            .get("x-custom-token")
            .unwrap()
            .to_str()
            .unwrap(),
        "tok-42"
    );

    let ts: i64 = req
        .headers
        .get("x-webhook-timestamp")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    let hub_sig = req
        .headers
        .get("x-hub-signature-256")
        .unwrap()
        .to_str()
        .unwrap();
    let wh_sig = req
        .headers
        .get("x-webhook-signature-256")
        .unwrap()
        .to_str()
        .unwrap();

    assert!(verify_hub_signature("my-top-secret", &req.body, hub_sig));
    assert!(!verify_hub_signature("wrong-secret", &req.body, hub_sig));
    assert!(verify_webhook_signature(
        "my-top-secret",
        ts,
        &req.body,
        wh_sig
    ));
    assert!(!verify_webhook_signature(
        "my-top-secret",
        ts + 1,
        &req.body,
        wh_sig
    ));

    let envelope: WebhookEnvelope = serde_json::from_slice(&req.body).unwrap();
    assert_eq!(envelope.event, "message");
    assert_eq!(envelope.device_id, "dev-1");
    assert_eq!(envelope.device_jid, "628987654321@s.whatsapp.net");
    assert_eq!(envelope.payload["body"], "Hello from test!");
    assert_eq!(envelope.payload["from_name"], "Alice");

    let persisted = WebhookRepo::get(&pool, &delivery_id).await.unwrap();
    assert_eq!(persisted.status, "delivered");
    assert_eq!(persisted.attempts, 1);
    assert_eq!(persisted.http_status, Some(200));

    server_handle.abort();
}

#[tokio::test]
async fn webhook_5xx_retry_truncates_body_and_recovers_across_restart() {
    let pool = create_in_memory_pool().await.unwrap();
    let long_err = "E".repeat(MAX_WEBHOOK_RESPONSE_BODY_BYTES + 500);
    let (url, state, server_handle) =
        start_mock_receiver(2, StatusCode::INTERNAL_SERVER_ERROR, long_err).await;

    let cfg = Arc::new(Config {
        allow_private_urls: true,
        whatsapp_webhook: Some(url),
        whatsapp_webhook_secret: "global-sec".to_string(),
        webhook_max_retries: 5,
        ..Config::default()
    });

    // First dispatcher runs initial attempt (gets 500 -> schedules retry #1).
    let dispatcher1 = WebhookDispatcher::with_config(
        pool.clone(),
        cfg.clone(),
        WebhookDispatcherConfig {
            max_concurrent_deliveries: 4,
            request_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_secs(60),
            backoff_base: Duration::ZERO,
        },
    );

    let event = sample_message_event(
        "dev-x",
        "628555@s.whatsapp.net",
        "628555@s.whatsapp.net",
        "retry me",
    );
    let enqueued = dispatcher1.handle_event(&event).await.unwrap();
    let id = enqueued[0].id.clone();

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let rec = WebhookRepo::get(&pool, &id).await.unwrap();
            if rec.attempts == 1 {
                break rec;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    let after_first = WebhookRepo::get(&pool, &id).await.unwrap();
    assert_eq!(after_first.status, "pending");
    assert_eq!(after_first.http_status, Some(500));
    assert_eq!(after_first.response_body.len(), MAX_WEBHOOK_RESPONSE_BODY_BYTES);

    // Simulate restart: drop dispatcher1 and construct a brand-new dispatcher2 sharing SQLite pool.
    drop(dispatcher1);
    let dispatcher2 = WebhookDispatcher::with_config(
        pool.clone(),
        cfg,
        WebhookDispatcherConfig {
            max_concurrent_deliveries: 4,
            request_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_millis(30),
            backoff_base: Duration::ZERO,
        },
    );

    let (_tx, rx) = tokio::sync::broadcast::channel(16);
    let (handle, shutdown_tx) = dispatcher2.spawn(rx);

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let rec = WebhookRepo::get(&pool, &id).await.unwrap();
            if rec.status == "delivered" {
                break rec;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("DB poller recovery did not complete retries");

    let _ = shutdown_tx.send(true);
    let _ = handle.await;

    let final_rec = WebhookRepo::get(&pool, &id).await.unwrap();
    assert_eq!(final_rec.status, "delivered");
    assert_eq!(final_rec.attempts, 3);
    assert_eq!(final_rec.http_status, Some(200));

    let captured = state.requests.lock().await;
    assert_eq!(captured.len(), 3);
    // Request ID must remain stable across retries.
    for (idx, req) in captured.iter().enumerate() {
        assert_eq!(
            req.headers
                .get("x-webhook-request-id")
                .unwrap()
                .to_str()
                .unwrap(),
            id
        );
        assert_eq!(
            req.headers
                .get("x-webhook-attempt")
                .unwrap()
                .to_str()
                .unwrap(),
            (idx + 1).to_string()
        );
    }

    server_handle.abort();
}

#[tokio::test]
async fn webhook_ssrf_rejection_when_allow_private_urls_false() {
    let pool = create_in_memory_pool().await.unwrap();
    let cfg = Arc::new(Config {
        allow_private_urls: false,
        whatsapp_webhook: Some("http://127.0.0.1:9999/hook".to_string()),
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::new(pool.clone(), cfg);

    let err = dispatcher
        .dispatch_test_webhook(None, WebhookTestRequest::default())
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::InvalidRequest(_)));

    // Pre-existing DB row targeting private IP must fail immediately without outbound call.
    WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "ssrf-row".to_string(),
            device_id: String::new(),
            event_type: "message".to_string(),
            target_url: "http://127.0.0.1:9999/hook".to_string(),
            payload_json: "{}".to_string(),
            max_attempts: 5,
            next_attempt_at: "2020-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    dispatcher.poll_due_once().await.unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let rec = WebhookRepo::get(&pool, "ssrf-row").await.unwrap();
            if rec.status == "failed" {
                break rec;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn webhook_filtering_and_test_replay() {
    // Ephemeral auth events must never go to external webhooks.
    let qr_ev = BackendEvent::DeviceQr {
        device_id: "d1".to_string(),
        device_jid: String::new(),
        timestamp: "2026-12-15T12:00:00Z".to_string(),
        qr_code: "qr".to_string(),
        qr_image_base64: "b64".to_string(),
        expires_in_secs: 60,
    };
    assert!(!should_dispatch_event(&qr_ev, &[], &[]));

    let group_msg = sample_message_event(
        "d1",
        "120363000111@g.us",
        "628111@s.whatsapp.net",
        "hi group",
    );
    assert!(!should_dispatch_event(
        &group_msg,
        &["message".to_string()],
        &["@g.us".to_string()]
    ));

    let direct_ignored = sample_message_event(
        "d1",
        "628999@s.whatsapp.net",
        "628999@s.whatsapp.net",
        "ignored",
    );
    assert!(!should_dispatch_event(
        &direct_ignored,
        &["message".to_string()],
        &["628999@s.whatsapp.net".to_string()]
    ));

    let allowed_msg = sample_message_event(
        "d1",
        "628111@s.whatsapp.net",
        "628111@s.whatsapp.net",
        "ok",
    );
    assert!(should_dispatch_event(
        &allowed_msg,
        &["message".to_string()],
        &["@g.us".to_string()]
    ));
    assert!(!should_dispatch_event(
        &allowed_msg,
        &["message.ack".to_string()],
        &[]
    ));

    // Test dispatch_test_webhook + replay_delivery
    let pool = create_in_memory_pool().await.unwrap();
    // 1st request returns 400 (permanent failure), 2nd returns 200 on replay.
    let (url, _state, server_handle) =
        start_mock_receiver(1, StatusCode::BAD_REQUEST, "bad".to_string()).await;
    let cfg = Arc::new(Config {
        allow_private_urls: true,
        whatsapp_webhook_secret: "sec".to_string(),
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::new(pool.clone(), cfg);

    let test_rec = dispatcher
        .dispatch_test_webhook(
            None,
            WebhookTestRequest {
                url: Some(url),
                secret: Some("override-sec".to_string()),
            },
        )
        .await
        .unwrap();
    assert_eq!(test_rec.event_type, "webhook.test");
    assert_eq!(test_rec.status, "failed");
    assert_eq!(test_rec.http_status, Some(400));

    let replayed = dispatcher.replay_delivery(&test_rec.id).await.unwrap();
    assert_eq!(replayed.status, "pending");

    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let rec = WebhookRepo::get(&pool, &test_rec.id).await.unwrap();
            if rec.status == "delivered" {
                break rec;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    })
    .await
    .unwrap();

    let listed = WebhookRepo::list(&pool, &WebhookDeliveryFilter::default())
        .await
        .unwrap();
    assert_eq!(listed.pagination.total, 1);

    server_handle.abort();
}

#[test]
fn retry_backoff_progression_with_jitter() {
    let base = Duration::from_secs(1);
    for (attempt, nominal_ms) in [(1, 1000u128), (2, 4000), (3, 16000), (4, 64000), (5, 256000)] {
        let d = compute_retry_backoff(attempt, base).as_millis();
        let min = nominal_ms * 80 / 100;
        let max = nominal_ms * 120 / 100;
        assert!(
            d >= min && d <= max,
            "attempt {attempt}: {d}ms outside [{min}, {max}]"
        );
    }
}

#[tokio::test]
async fn webhook_transient_dns_retries_with_backoff_until_max_attempts() {
    let pool = create_in_memory_pool().await.unwrap();
    let cfg = Arc::new(Config {
        allow_private_urls: false,
        webhook_max_retries: 3,
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::with_config(
        pool.clone(),
        cfg,
        WebhookDispatcherConfig {
            max_concurrent_deliveries: 2,
            request_timeout: Duration::from_secs(2),
            poll_interval: Duration::from_secs(60),
            backoff_base: Duration::ZERO,
        },
    );

    WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "dns-retry-row".to_string(),
            device_id: String::new(),
            event_type: "message".to_string(),
            target_url: "http://nonexistent.invalid/hook".to_string(),
            payload_json: "{}".to_string(),
            max_attempts: 3,
            next_attempt_at: "2020-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    for expected_attempt in 1..=3 {
        assert_eq!(dispatcher.poll_due_once().await.unwrap(), 1);
        let rec = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let r = WebhookRepo::get(&pool, "dns-retry-row").await.unwrap();
                if r.attempts == expected_attempt {
                    break r;
                }
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
        })
        .await
        .expect("timed out waiting for DNS attempt");

        assert_eq!(rec.http_status, None);
        assert!(!rec.last_error.is_empty());
        if expected_attempt < 3 {
            assert_eq!(rec.status, "pending");
        } else {
            assert_eq!(rec.status, "failed");
        }
    }
}

#[tokio::test]
async fn webhook_3xx_non_retryable_and_408_429_retryable() {
    // 1) 3xx redirect response is non-retryable -> fails on attempt 1
    let pool = create_in_memory_pool().await.unwrap();
    let (url_302, _st_302, h_302) =
        start_mock_receiver(5, StatusCode::FOUND, "redirected".to_string()).await;
    let cfg = Arc::new(Config {
        allow_private_urls: true,
        webhook_max_retries: 5,
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::with_config(
        pool.clone(),
        cfg.clone(),
        WebhookDispatcherConfig {
            max_concurrent_deliveries: 4,
            request_timeout: Duration::from_secs(5),
            poll_interval: Duration::from_secs(60),
            backoff_base: Duration::ZERO,
        },
    );

    let row_302 = WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "row-302".to_string(),
            device_id: String::new(),
            event_type: "message".to_string(),
            target_url: url_302,
            payload_json: "{}".to_string(),
            max_attempts: 5,
            next_attempt_at: "2020-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    dispatcher.deliver_record(&row_302, None).await;
    let rec_302 = WebhookRepo::get(&pool, "row-302").await.unwrap();
    assert_eq!(rec_302.status, "failed");
    assert_eq!(rec_302.attempts, 1);
    assert_eq!(rec_302.http_status, Some(302));
    h_302.abort();

    // 2) 408 and 429 are retryable -> succeeds on attempt 3 (200 OK)
    let statuses = Arc::new(Mutex::new(std::collections::VecDeque::from([
        StatusCode::REQUEST_TIMEOUT,
        StatusCode::TOO_MANY_REQUESTS,
        StatusCode::OK,
    ])));
    let statuses_clone = Arc::clone(&statuses);
    let app = Router::new().route(
        "/seq",
        post(move || {
            let q = Arc::clone(&statuses_clone);
            async move {
                let code = q.lock().await.pop_front().unwrap_or(StatusCode::OK);
                (code, format!("status-{}", code.as_u16()))
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let h_seq = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "row-408-429".to_string(),
            device_id: String::new(),
            event_type: "message".to_string(),
            target_url: format!("http://{addr}/seq"),
            payload_json: "{}".to_string(),
            max_attempts: 5,
            next_attempt_at: "2020-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    // Attempt 1 -> 408 -> pending
    assert_eq!(dispatcher.poll_due_once().await.unwrap(), 1);
    let r1 = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let r = WebhookRepo::get(&pool, "row-408-429").await.unwrap();
            if r.attempts == 1 {
                break r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(r1.status, "pending");
    assert_eq!(r1.http_status, Some(408));

    // Attempt 2 -> 429 -> pending
    assert_eq!(dispatcher.poll_due_once().await.unwrap(), 1);
    let r2 = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let r = WebhookRepo::get(&pool, "row-408-429").await.unwrap();
            if r.attempts == 2 {
                break r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(r2.status, "pending");
    assert_eq!(r2.http_status, Some(429));

    // Attempt 3 -> 200 -> delivered
    assert_eq!(dispatcher.poll_due_once().await.unwrap(), 1);
    let r3 = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let r = WebhookRepo::get(&pool, "row-408-429").await.unwrap();
            if r.attempts == 3 {
                break r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(r3.status, "delivered");
    assert_eq!(r3.http_status, Some(200));

    h_seq.abort();
}

#[tokio::test]
async fn webhook_replay_rejected_while_in_flight() {
    let pool = create_in_memory_pool().await.unwrap();
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let started_clone = Arc::clone(&started);
    let release_clone = Arc::clone(&release);

    let app = Router::new().route(
        "/slow",
        post(move || {
            let s = Arc::clone(&started_clone);
            let r = Arc::clone(&release_clone);
            async move {
                s.notify_one();
                r.notified().await;
                (StatusCode::OK, "done")
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let cfg = Arc::new(Config {
        allow_private_urls: true,
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::new(pool.clone(), cfg);

    WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "inflight-row".to_string(),
            device_id: String::new(),
            event_type: "message".to_string(),
            target_url: format!("http://{addr}/slow"),
            payload_json: "{}".to_string(),
            max_attempts: 3,
            next_attempt_at: "2020-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    assert_eq!(dispatcher.poll_due_once().await.unwrap(), 1);
    tokio::time::timeout(Duration::from_secs(3), started.notified())
        .await
        .expect("slow receiver did not receive request");

    let err = dispatcher
        .replay_delivery("inflight-row")
        .await
        .unwrap_err();
    assert!(
        matches!(err, AppError::InvalidRequest(ref m) if m.contains("in flight")),
        "expected in-flight rejection, got {err:?}"
    );

    // Release slow receiver and wait for completion
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let r = WebhookRepo::get(&pool, "inflight-row").await.unwrap();
            if r.status == "delivered" {
                break r;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // Now replay succeeds
    release.notify_one();
    let replayed = dispatcher.replay_delivery("inflight-row").await.unwrap();
    assert_eq!(replayed.status, "pending");

    server_handle.abort();
}

#[tokio::test]
async fn webhook_graceful_shutdown_drains_in_flight_tasks() {
    let pool = create_in_memory_pool().await.unwrap();
    let started = Arc::new(Notify::new());
    let started_clone = Arc::clone(&started);

    let app = Router::new().route(
        "/drain",
        post(move || {
            let s = Arc::clone(&started_clone);
            async move {
                s.notify_one();
                tokio::time::sleep(Duration::from_millis(150)).await;
                (StatusCode::OK, "drained")
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let cfg = Arc::new(Config {
        allow_private_urls: true,
        whatsapp_webhook: Some(format!("http://{addr}/drain")),
        whatsapp_webhook_secret: "drain-sec".to_string(),
        ..Config::default()
    });
    let dispatcher = WebhookDispatcher::with_config(
        pool.clone(),
        cfg,
        WebhookDispatcherConfig {
            poll_interval: Duration::from_secs(60),
            ..WebhookDispatcherConfig::default()
        },
    );

    let (tx, rx) = tokio::sync::broadcast::channel(16);
    let (handle, shutdown_tx) = dispatcher.spawn(rx);

    let ev = sample_message_event(
        "drain-dev",
        "628111@s.whatsapp.net",
        "628111@s.whatsapp.net",
        "drain me",
    );
    tx.send(ev).unwrap();

    // Wait until the slow HTTP request is actively executing
    tokio::time::timeout(Duration::from_secs(3), started.notified())
        .await
        .expect("drain webhook did not start");

    // Signal shutdown immediately while the request is still sleeping for 150ms.
    let _ = shutdown_tx.send(true);
    tokio::time::timeout(Duration::from_secs(3), handle)
        .await
        .expect("WebhookDispatcher::run did not exit within timeout")
        .unwrap();

    // By the time run() returns, the in-flight delivery MUST have completed and persisted.
    let listed = WebhookRepo::list(&pool, &WebhookDeliveryFilter::default())
        .await
        .unwrap();
    assert_eq!(listed.data.len(), 1);
    assert_eq!(listed.data[0].status, "delivered");
    assert_eq!(listed.data[0].attempts, 1);

    server_handle.abort();
}
