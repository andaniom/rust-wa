mod common;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::post;
use rust_wa_core::config::Config;
use rust_wa_core::db::webhooks::WebhookRepo;
use rust_wa_core::domain::{BackendEvent, MessageEventPayload};
use rust_wa_workers::{verify_hub_signature, verify_webhook_signature};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::oneshot;

use crate::common::{TestHarness, TestWsClient, wait_until};

#[derive(Clone, Debug)]
struct CapturedWebhook {
    headers: HashMap<String, String>,
    raw_body: Vec<u8>,
    json: Value,
}

async fn spawn_webhook_receiver() -> (
    String,
    Arc<Mutex<Vec<CapturedWebhook>>>,
    oneshot::Sender<()>,
) {
    let captured = Arc::new(Mutex::new(Vec::<CapturedWebhook>::new()));
    let state = Arc::clone(&captured);

    let app = Router::new().route(
        "/hook",
        post(move |headers: HeaderMap, body: Bytes| {
            let state = Arc::clone(&state);
            async move {
                let mut hdr_map = HashMap::new();
                for (k, v) in &headers {
                    if let Ok(s) = v.to_str() {
                        hdr_map.insert(k.as_str().to_ascii_lowercase(), s.to_string());
                    }
                }
                let parsed: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                state.lock().unwrap().push(CapturedWebhook {
                    headers: hdr_map,
                    raw_body: body.to_vec(),
                    json: parsed,
                });
                StatusCode::OK
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind webhook listener");
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await;
    });

    (format!("http://{addr}/hook"), captured, tx)
}

#[tokio::test]
async fn webhook_dispatch_hmac_signing_test_replay_and_websocket_stream() {
    let h = TestHarness::new().await;
    h.create_and_pair_device("wh-dev", "628111000444", "HookDev")
        .await;

    let (hook_url, captured, hook_shutdown) = spawn_webhook_receiver().await;
    let secret = "super-webhook-secret";

    // Spawn WebhookDispatcher & WsHub against DeviceManager event stream
    let (wh_handle, wh_stop) = h
        .webhook_dispatcher
        .spawn(h.device_manager.subscribe_events());
    let (ws_handle, ws_stop) = h.ws_hub.spawn(h.device_manager.subscribe_events());

    // Configure device webhook via PATCH /devices/{id}/webhook
    let (st, _, patched) = h
        .request_json(
            Method::PATCH,
            "/devices/wh-dev/webhook",
            &[],
            Some(&json!({
                "webhook_url": hook_url,
                "webhook_secret": secret,
                "webhook_headers": { "X-Custom-Tenant": "acme-42" }
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(patched["results"]["webhook_secret_set"], true);
    assert_eq!(
        patched["results"]["webhook_header_names"],
        json!(["X-Custom-Tenant"])
    );

    let (st, _, got_cfg) = h
        .request_json(Method::GET, "/devices/wh-dev/webhook", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(got_cfg["results"]["webhook_url"], hook_url);

    // Inject incoming WhatsApp message event
    h.backend
        .inject_incoming_event(
            "wh-dev",
            BackendEvent::Message(Box::new(MessageEventPayload {
                device_id: "wh-dev".to_string(),
                device_jid: "628111000444@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:30:00Z".to_string(),
                id: "MSG-WH-1".to_string(),
                chat_id: "628999888777@s.whatsapp.net".to_string(),
                from: "628999888777@s.whatsapp.net".to_string(),
                from_name: "John Doe".to_string(),
                is_from_me: false,
                body: "Hello webhook!".to_string(),
                media_type: String::new(),
                filename: String::new(),
                mime_type: String::new(),
                url: String::new(),
                direct_path: String::new(),
                media_key: None,
                file_sha256: None,
                file_enc_sha256: None,
                file_length: 0,
                context_metadata: Value::Null,
            })),
        )
        .await
        .unwrap();

    // Wait for webhook POST arrival of the injected message event
    wait_until(|| async {
        captured
            .lock()
            .unwrap()
            .iter()
            .any(|w| w.json["event"] == "message" && w.json["payload"]["id"] == "MSG-WH-1")
    })
    .await;

    let msg_hook = {
        let guard = captured.lock().unwrap();
        assert!(
            !guard.iter().any(|w| {
                let ev = w.json["event"].as_str().unwrap_or("");
                ev == "device.paired" || ev == "device.connected"
            }),
            "unexpected pairing lifecycle webhook dispatched after create_and_pair_device: {guard:?}"
        );
        guard
            .iter()
            .find(|w| w.json["event"] == "message" && w.json["payload"]["id"] == "MSG-WH-1")
            .cloned()
            .expect("captured message webhook")
    };
    assert_eq!(msg_hook.json["event"], "message");
    assert_eq!(msg_hook.json["device_id"], "wh-dev");
    assert_eq!(msg_hook.json["device_jid"], "628111000444@s.whatsapp.net");
    assert_eq!(msg_hook.json["payload"]["id"], "MSG-WH-1");
    assert_eq!(msg_hook.json["payload"]["body"], "Hello webhook!");
    assert_eq!(
        msg_hook
            .headers
            .get("x-custom-tenant")
            .map(String::as_str),
        Some("acme-42")
    );

    let hub_sig = msg_hook
        .headers
        .get("x-hub-signature-256")
        .expect("X-Hub-Signature-256");
    let wh_sig = msg_hook
        .headers
        .get("x-webhook-signature-256")
        .expect("X-Webhook-Signature-256");
    let wh_ts: i64 = msg_hook
        .headers
        .get("x-webhook-timestamp")
        .expect("X-Webhook-Timestamp")
        .parse()
        .expect("numeric timestamp");
    assert!(verify_hub_signature(secret, &msg_hook.raw_body, hub_sig));
    assert!(verify_webhook_signature(
        secret,
        wh_ts,
        &msg_hook.raw_body,
        wh_sig
    ));

    // Verify GET /webhooks/deliveries records delivered status for the message event
    wait_until(|| async {
        let (st, _, dels) = h
            .request_json(
                Method::GET,
                "/webhooks/deliveries?device_id=wh-dev&status=delivered",
                &[],
                None,
            )
            .await;
        st == StatusCode::OK
            && dels["results"]["data"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|r| r["event_type"] == "message"))
    })
    .await;

    let (st, _, deliveries) = h
        .request_json(
            Method::GET,
            "/webhooks/deliveries?device_id=wh-dev",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let delivery_id = deliveries["results"]["data"]
        .as_array()
        .expect("deliveries data array")
        .iter()
        .find(|r| r["event_type"] == "message")
        .expect("message delivery record")["id"]
        .as_str()
        .unwrap()
        .to_string();

    // POST /webhooks/test
    let (st, _, test_wh) = h
        .request_json(
            Method::POST,
            "/webhooks/test?device_id=wh-dev",
            &[],
            Some(&json!({})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(test_wh["results"]["event_type"], "webhook.test");
    assert_eq!(test_wh["results"]["status"], "delivered");
    wait_until(|| async {
        captured
            .lock()
            .unwrap()
            .iter()
            .any(|w| w.json["event"] == "webhook.test")
    })
    .await;

    // POST /webhooks/deliveries/{id}/replay
    let (st, _, replayed) = h
        .request_json(
            Method::POST,
            &format!("/webhooks/deliveries/{delivery_id}/replay"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(replayed["results"]["id"], delivery_id);

    wait_until(|| async {
        captured
            .lock()
            .unwrap()
            .iter()
            .filter(|w| w.json["event"] == "message" && w.json["payload"]["id"] == "MSG-WH-1")
            .count()
            >= 2
    })
    .await;

    // WebSocket /ws real TCP upgrade via POST /ws/ticket
    let (server_addr, server_stop, server_handle) = h.spawn_tcp_server().await;

    let (st, _, ticket_resp) = h
        .request_json(Method::POST, "/ws/ticket", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let ticket = ticket_resp["results"]["ticket"].as_str().unwrap();

    let mut ws = TestWsClient::connect(
        server_addr,
        &format!("/ws?ticket={ticket}&device_id=wh-dev"),
        &[],
    )
    .await
    .expect("connect websocket with valid ticket");

    h.backend
        .inject_incoming_event(
            "wh-dev",
            BackendEvent::Message(Box::new(MessageEventPayload {
                device_id: "wh-dev".to_string(),
                device_jid: "628111000444@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:35:00Z".to_string(),
                id: "MSG-WS-1".to_string(),
                chat_id: "628999888777@s.whatsapp.net".to_string(),
                from: "628999888777@s.whatsapp.net".to_string(),
                from_name: "WS Peer".to_string(),
                is_from_me: false,
                body: "Live WS frame!".to_string(),
                media_type: String::new(),
                filename: String::new(),
                mime_type: String::new(),
                url: String::new(),
                direct_path: String::new(),
                media_key: None,
                file_sha256: None,
                file_enc_sha256: None,
                file_length: 0,
                context_metadata: Value::Null,
            })),
        )
        .await
        .unwrap();

    let frame_text = ws.read_text_frame(Duration::from_secs(3)).await;
    let frame_json: Value = serde_json::from_str(&frame_text).expect("valid WS JSON frame");
    assert_eq!(frame_json["event"], "message");
    assert_eq!(frame_json["device_id"], "wh-dev");
    assert_eq!(frame_json["payload"]["id"], "MSG-WS-1");
    assert_eq!(frame_json["payload"]["body"], "Live WS frame!");

    drop(ws);
    let _ = server_stop.send(());
    let _ = server_handle.await;
    let _ = wh_stop.send(true);
    let _ = ws_stop.send(true);
    let _ = wh_handle.await;
    let _ = ws_handle.await;
    let _ = hook_shutdown.send(());
}

#[tokio::test]
async fn ws_ticket_replay_rejected_and_device_id_isolation_enforced() {
    let h = TestHarness::with_config(Config {
        basic_auth: Some("admin:secret".to_string()),
        allow_private_urls: true,
        ..Config::default()
    })
    .await;
    let auth = crate::common::basic_auth_header("admin", "secret");
    h.create_and_pair_device("dev-a", "628111000101", "DevA")
        .await;
    h.create_and_pair_device("dev-b", "628111000102", "DevB")
        .await;

    let (ws_handle, ws_stop) = h.ws_hub.spawn(h.device_manager.subscribe_events());
    let (server_addr, server_stop, server_handle) = h.spawn_tcp_server().await;

    // 1. Issue ticket and consume it once -> 101 OK
    let (st, _, t1_resp) = h
        .request_json(
            Method::POST,
            "/ws/ticket",
            &[(axum::http::header::AUTHORIZATION.as_str(), &auth)],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let t1 = t1_resp["results"]["ticket"].as_str().unwrap().to_string();

    let mut ws1 = TestWsClient::connect(server_addr, &format!("/ws?ticket={t1}&device_id=dev-a"), &[])
        .await
        .expect("first WS connect with valid ticket must succeed");

    // 2. Replaying the same ticket -> 401 Unauthorized
    let replay_err = TestWsClient::connect(server_addr, &format!("/ws?ticket={t1}&device_id=dev-a"), &[])
        .await
        .err()
        .expect("replaying single-use WS ticket must fail");
    assert_eq!(replay_err.0, 401);

    // 3. ?device_id=dev-a isolation: dev-b event must be suppressed, dev-a event delivered
    let make_msg = |dev: &str, id: &str, body: &str| {
        BackendEvent::Message(Box::new(MessageEventPayload {
            device_id: dev.to_string(),
            device_jid: "628111000101@s.whatsapp.net".to_string(),
            timestamp: "2026-12-16T01:10:00Z".to_string(),
            id: id.to_string(),
            chat_id: "628999000111@s.whatsapp.net".to_string(),
            from: "628999000111@s.whatsapp.net".to_string(),
            from_name: "Peer".to_string(),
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
            context_metadata: Value::Null,
        }))
    };

    h.backend
        .inject_incoming_event("dev-b", make_msg("dev-b", "MSG-B-1", "Should not reach dev-a"))
        .await
        .unwrap();
    h.backend
        .inject_incoming_event("dev-a", make_msg("dev-a", "MSG-A-1", "Only for dev-a"))
        .await
        .unwrap();

    let frame = ws1.read_text_frame(Duration::from_secs(3)).await;
    let parsed: Value = serde_json::from_str(&frame).unwrap();
    assert_eq!(parsed["device_id"], "dev-a");
    assert_eq!(parsed["payload"]["id"], "MSG-A-1");

    drop(ws1);
    let _ = server_stop.send(());
    let _ = server_handle.await;
    let _ = ws_stop.send(true);
    let _ = ws_handle.await;
}

#[tokio::test]
async fn webhook_dispatcher_5xx_retry_exhaustion_and_event_filtering() {
    let h = TestHarness::with_config(Config {
        allow_private_urls: true,
        webhook_max_retries: 2,
        ..Config::default()
    })
    .await;
    h.create_and_pair_device("wh-fail-dev", "628111000445", "FailHook")
        .await;

    let attempts_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts_clone = Arc::clone(&attempts_seen);
    let app = Router::new().route(
        "/always-500",
        post(move || {
            let hits = Arc::clone(&attempts_clone);
            async move {
                hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                StatusCode::INTERNAL_SERVER_ERROR
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop_rx.await;
            })
            .await;
    });

    // Subscribe only to "message" events
    let (st, _, _) = h
        .request_json(
            Method::PATCH,
            "/devices/wh-fail-dev/webhook",
            &[],
            Some(&json!({
                "webhook_url": format!("http://{addr}/always-500"),
                "webhook_events": ["message"]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (wh_handle, wh_stop) = h
        .webhook_dispatcher
        .spawn(h.device_manager.subscribe_events());

    // Non-subscribed event ("message.ack") must be filtered out and never enqueued
    h.backend
        .inject_incoming_event(
            "wh-fail-dev",
            BackendEvent::MessageAck {
                device_id: "wh-fail-dev".to_string(),
                device_jid: "628111000445@s.whatsapp.net".to_string(),
                timestamp: "2026-12-16T01:15:00Z".to_string(),
                chat_id: "628999000111@s.whatsapp.net".to_string(),
                from: "628999000111@s.whatsapp.net".to_string(),
                message_ids: vec!["ACK-1".to_string()],
                ack_type: "read".to_string(),
            },
        )
        .await
        .unwrap();

    // Subscribed event ("message") retries up to max_attempts (2) and ends in status = "failed"
    h.backend
        .inject_incoming_event(
            "wh-fail-dev",
            BackendEvent::Message(Box::new(MessageEventPayload {
                device_id: "wh-fail-dev".to_string(),
                device_jid: "628111000445@s.whatsapp.net".to_string(),
                timestamp: "2026-12-16T01:16:00Z".to_string(),
                id: "MSG-500-1".to_string(),
                chat_id: "628999000111@s.whatsapp.net".to_string(),
                from: "628999000111@s.whatsapp.net".to_string(),
                from_name: "Peer".to_string(),
                is_from_me: false,
                body: "Trigger 500".to_string(),
                media_type: String::new(),
                filename: String::new(),
                mime_type: String::new(),
                url: String::new(),
                direct_path: String::new(),
                media_key: None,
                file_sha256: None,
                file_enc_sha256: None,
                file_length: 0,
                context_metadata: Value::Null,
            })),
        )
        .await
        .unwrap();

    wait_until(|| async {
        let page = WebhookRepo::list(
            &h.pool,
            &rust_wa_core::domain::WebhookDeliveryFilter {
                device_id: Some("wh-fail-dev".to_string()),
                status: Some("failed".to_string()),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        page.data.iter().any(|d| d.event_type == "message")
    })
    .await;

    let all_deliveries = WebhookRepo::list(
        &h.pool,
        &rust_wa_core::domain::WebhookDeliveryFilter {
            device_id: Some("wh-fail-dev".to_string()),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(!all_deliveries.data.iter().any(|d| d.event_type == "message.ack"));
    assert_eq!(attempts_seen.load(std::sync::atomic::Ordering::SeqCst), 2);

    let _ = wh_stop.send(true);
    let _ = wh_handle.await;
    let _ = stop_tx.send(());
}
