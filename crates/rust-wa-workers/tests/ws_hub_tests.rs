use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::{Query, State, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use rust_wa_core::config::Config;
use rust_wa_core::db::create_in_memory_pool;
use rust_wa_core::db::idempotency::{IdempotencyRepo, IdempotencyReserveResult};
use rust_wa_core::domain::{BackendEvent, CreateDeviceRequest, WebhookEnvelope};
use rust_wa_whatsapp::{DeviceManager, MockWhatsAppBackend};
use rust_wa_workers::{IdempotencyPruner, WsHub};
use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[tokio::test]
async fn ws_ticket_is_single_use_and_expires() {
    let hub = WsHub::with_ticket_ttl(Duration::from_millis(60));
    let t1 = hub.issue_ticket().await;
    assert!(hub.consume_ticket(&t1.ticket).await);
    // Single-use: second consume must fail
    assert!(!hub.consume_ticket(&t1.ticket).await);

    let t2 = hub.issue_ticket().await;
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert!(!hub.consume_ticket(&t2.ticket).await);
    assert!(!hub.consume_ticket("").await);
}

#[tokio::test]
async fn ws_hub_fans_out_qr_and_device_events() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-ws-test-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool, cfg, backend);

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("ws-dev".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();

    let hub = WsHub::new();
    let mut sub = hub.subscribe();
    let (handle, shutdown_tx) = hub.spawn(mgr.subscribe_events());

    // Trigger QR login -> emits `device.qr` through DeviceManager -> WsHub
    let _qr = mgr.login_qr("ws-dev").await.unwrap();

    let env = tokio::time::timeout(Duration::from_secs(2), sub.recv())
        .await
        .expect("timed out waiting for device.qr on WsHub")
        .unwrap();
    assert_eq!(env.event, "device.qr");
    assert_eq!(env.device_id, "ws-dev");
    assert!(env.payload["qr_code"].as_str().is_some());
    assert!(env.payload["qr_image_base64"].as_str().is_some());

    // Also verify direct publish of pair_code
    hub.publish_event(&BackendEvent::DevicePairCode {
        device_id: "ws-dev".to_string(),
        device_jid: String::new(),
        timestamp: "2026-12-15T12:00:00Z".to_string(),
        pair_code: "ABCD1234".to_string(),
    });
    let env2 = sub.recv().await.unwrap();
    assert_eq!(env2.event, "device.pair_code");
    assert_eq!(env2.payload["pair_code"], "ABCD1234");

    let _ = shutdown_tx.send(true);
    let _ = handle.await;
    let _ = std::fs::remove_dir_all(&storage_dir);
}

#[tokio::test]
async fn idempotency_pruner_deletes_expired_rows_only() {
    let pool = create_in_memory_pool().await.unwrap();

    // Insert one expired key and one active key
    sqlx::query(
        r#"
        INSERT INTO idempotency_keys (scope, key, target_hash, response_json, expires_at, created_at)
        VALUES
            ('send:d1', 'expired-k', 'h1', '{}', '2020-01-01T00:00:00Z', '2020-01-01T00:00:00Z'),
            ('send:d1', 'active-k', 'h2', '{}', '2099-01-01T00:00:00Z', '2026-01-01T00:00:00Z')
        "#,
    )
    .execute(&pool)
    .await
    .unwrap();

    let pruner = IdempotencyPruner::new(pool.clone());
    let pruned = pruner.prune_once().await.unwrap();
    assert_eq!(pruned, 1);

    let active_res = IdempotencyRepo::check_and_reserve(&pool, "send:d1", "active-k", "h2", 600)
        .await
        .unwrap();
    assert_eq!(active_res, IdempotencyReserveResult::Replay("{}".to_string()));
}

#[derive(Deserialize)]
struct WsTestQuery {
    ticket: Option<String>,
    device_id: Option<String>,
}

async fn ws_test_upgrade(
    State(hub): State<WsHub>,
    Query(query): Query<WsTestQuery>,
    ws: WebSocketUpgrade,
) -> impl IntoResponse {
    let ticket = query.ticket.as_deref().unwrap_or("");
    if !hub.consume_ticket(ticket).await {
        return (StatusCode::UNAUTHORIZED, "invalid or expired ticket").into_response();
    }
    let device_id = query.device_id;
    ws.on_upgrade(move |socket| async move {
        hub.handle_socket(socket, device_id).await;
    })
    .into_response()
}

struct MiniWsClient {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl MiniWsClient {
    async fn connect(addr: SocketAddr, path_and_query: &str) -> Result<Self, u16> {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let req = format!(
            "GET {path_and_query} HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).await.unwrap();

        let mut raw = Vec::new();
        let header_end = loop {
            let mut tmp = [0u8; 1024];
            let n = stream.read(&mut tmp).await.unwrap();
            assert!(n > 0, "unexpected EOF during handshake");
            raw.extend_from_slice(&tmp[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };

        let header_str = String::from_utf8_lossy(&raw[..header_end]);
        let status_code = header_str
            .lines()
            .next()
            .unwrap_or("")
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);

        if status_code != 101 {
            return Err(status_code);
        }

        let accept_ok = header_str.lines().any(|line| {
            line.split_once(':').is_some_and(|(k, v)| {
                k.trim().eq_ignore_ascii_case("sec-websocket-accept")
                    && v.trim() == "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
            })
        });
        assert!(accept_ok, "missing valid Sec-WebSocket-Accept: {header_str}");

        Ok(Self {
            stream,
            buf: raw[header_end..].to_vec(),
        })
    }

    async fn read_more(&mut self) {
        let mut tmp = [0u8; 2048];
        let n = self.stream.read(&mut tmp).await.unwrap();
        assert!(n > 0, "unexpected EOF reading websocket frame");
        self.buf.extend_from_slice(&tmp[..n]);
    }

    async fn read_text_frame(&mut self, timeout_dur: Duration) -> String {
        tokio::time::timeout(timeout_dur, async {
            loop {
                while self.buf.len() < 2 {
                    self.read_more().await;
                }
                let b0 = self.buf[0];
                let b1 = self.buf[1];
                let opcode = b0 & 0x0f;
                assert_eq!(b1 & 0x80, 0, "server frames must not be masked");

                let mut idx = 2usize;
                let len7 = (b1 & 0x7f) as usize;
                let payload_len = if len7 < 126 {
                    len7
                } else if len7 == 126 {
                    while self.buf.len() < idx + 2 {
                        self.read_more().await;
                    }
                    let len = u16::from_be_bytes([self.buf[idx], self.buf[idx + 1]]) as usize;
                    idx += 2;
                    len
                } else {
                    while self.buf.len() < idx + 8 {
                        self.read_more().await;
                    }
                    let len = u64::from_be_bytes(self.buf[idx..idx + 8].try_into().unwrap())
                        as usize;
                    idx += 8;
                    len
                };

                while self.buf.len() < idx + payload_len {
                    self.read_more().await;
                }
                let payload = self.buf[idx..idx + payload_len].to_vec();
                self.buf.drain(..idx + payload_len);

                if opcode == 0x1 {
                    return String::from_utf8(payload).unwrap();
                }
            }
        })
        .await
        .expect("timed out waiting for WS text frame")
    }
}

#[tokio::test]
async fn ws_hub_handle_socket_upgrade_ticket_replay_and_device_filter() {
    let hub = WsHub::new();
    let app = Router::new()
        .route("/ws", get(ws_test_upgrade))
        .with_state(hub.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    // 1) Upgrade with valid ticket and ?device_id=dev-a
    let t1 = hub.issue_ticket().await;
    let mut filtered_ws =
        MiniWsClient::connect(addr, &format!("/ws?ticket={}&device_id=dev-a", t1.ticket))
            .await
            .expect("valid ticket must upgrade to 101");

    // 2) Replaying the same single-use ticket must be rejected with 401
    let replay_status =
        MiniWsClient::connect(addr, &format!("/ws?ticket={}&device_id=dev-a", t1.ticket))
            .await
            .err()
            .expect("replayed ticket must fail");
    assert_eq!(replay_status, 401);

    // 3) Connect a second unfiltered socket (receives all devices)
    let t2 = hub.issue_ticket().await;
    let mut unfiltered_ws = MiniWsClient::connect(addr, &format!("/ws?ticket={}", t2.ticket))
        .await
        .expect("second valid ticket must upgrade to 101");

    // 4) Publish event for dev-b first, then dev-a
    hub.publish_event(&BackendEvent::DevicePairCode {
        device_id: "dev-b".to_string(),
        device_jid: String::new(),
        timestamp: "2026-12-16T00:00:00Z".to_string(),
        pair_code: "CODE-B".to_string(),
    });
    hub.publish_event(&BackendEvent::DevicePairCode {
        device_id: "dev-a".to_string(),
        device_jid: String::new(),
        timestamp: "2026-12-16T00:00:01Z".to_string(),
        pair_code: "CODE-A".to_string(),
    });

    // Filtered socket must skip dev-b and receive only dev-a
    let filtered_text = filtered_ws.read_text_frame(Duration::from_secs(2)).await;
    let filtered_env: WebhookEnvelope = serde_json::from_str(&filtered_text).unwrap();
    assert_eq!(filtered_env.device_id, "dev-a");
    assert_eq!(filtered_env.payload["pair_code"], "CODE-A");

    // Unfiltered socket must receive both dev-b and dev-a in order
    let unf1_text = unfiltered_ws.read_text_frame(Duration::from_secs(2)).await;
    let unf1_env: WebhookEnvelope = serde_json::from_str(&unf1_text).unwrap();
    assert_eq!(unf1_env.device_id, "dev-b");
    assert_eq!(unf1_env.payload["pair_code"], "CODE-B");

    let unf2_text = unfiltered_ws.read_text_frame(Duration::from_secs(2)).await;
    let unf2_env: WebhookEnvelope = serde_json::from_str(&unf2_text).unwrap();
    assert_eq!(unf2_env.device_id, "dev-a");
    assert_eq!(unf2_env.payload["pair_code"], "CODE-A");

    server_handle.abort();
}
