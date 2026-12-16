#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, Request, StatusCode};
use base64::Engine;
use bytes::Bytes;
use rust_wa_core::config::Config;
use rust_wa_core::db::create_in_memory_pool;
use rust_wa_core::domain::{BackendEvent, CreateDeviceRequest};
use rust_wa_server::{AppState, build_router};
use rust_wa_whatsapp::{DeviceManager, MockDeviceClient, MockWhatsAppBackend};
use rust_wa_workers::{
    BlastWorker, BlastWorkerConfig, ScheduleWorker, ScheduleWorkerConfig, WebhookDispatcher,
    WebhookDispatcherConfig, WsHub,
};
use serde_json::Value;
use sqlx::SqlitePool;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tower::ServiceExt;
use uuid::Uuid;

pub struct TestHarness {
    pub config: Arc<Config>,
    pub pool: SqlitePool,
    pub backend: Arc<MockWhatsAppBackend>,
    pub device_manager: DeviceManager,
    pub ws_hub: WsHub,
    pub webhook_dispatcher: WebhookDispatcher,
    pub blast_worker: BlastWorker,
    pub schedule_worker: ScheduleWorker,
    pub state: AppState,
    pub router: Router,
    pub storage_dir: PathBuf,
}

impl TestHarness {
    pub async fn new() -> Self {
        Self::with_config(Config {
            allow_private_urls: true,
            ..Config::default()
        })
        .await
    }

    pub async fn with_config(mut config: Config) -> Self {
        let storage_dir =
            std::env::temp_dir().join(format!("rust-wa-server-e2e-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&storage_dir).expect("create temp storage dir");
        config.storage_dir = storage_dir.clone();

        let config = Arc::new(config);
        let pool = create_in_memory_pool()
            .await
            .expect("create in-memory sqlite pool");
        let backend = Arc::new(MockWhatsAppBackend::new());
        let device_manager =
            DeviceManager::new(pool.clone(), Arc::clone(&config), backend.clone());
        device_manager.boot().await.expect("boot device manager");

        let ws_hub = WsHub::new();
        let webhook_dispatcher = WebhookDispatcher::with_config(
            pool.clone(),
            Arc::clone(&config),
            WebhookDispatcherConfig {
                poll_interval: Duration::from_millis(100),
                backoff_base: Duration::from_millis(50),
                ..WebhookDispatcherConfig::default()
            },
        );
        let blast_worker = BlastWorker::with_config(
            pool.clone(),
            Arc::clone(&config),
            device_manager.clone(),
            BlastWorkerConfig {
                poll_interval: Duration::from_millis(100),
                enable_jitter: false,
            },
        );
        let schedule_worker = ScheduleWorker::with_config(
            pool.clone(),
            Arc::clone(&config),
            device_manager.clone(),
            ScheduleWorkerConfig {
                poll_interval: Duration::from_millis(100),
                retry_backoff_secs: 1,
            },
        );

        let state = AppState::new(
            Arc::clone(&config),
            pool.clone(),
            device_manager.clone(),
            ws_hub.clone(),
            webhook_dispatcher.clone(),
            blast_worker.clone(),
            schedule_worker.clone(),
        );
        let router = build_router(state.clone());

        Self {
            config,
            pool,
            backend,
            device_manager,
            ws_hub,
            webhook_dispatcher,
            blast_worker,
            schedule_worker,
            state,
            router,
            storage_dir,
        }
    }

    pub async fn request(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Body,
    ) -> (StatusCode, HeaderMap, Bytes) {
        let mut builder = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        let req = builder.body(body).expect("build request");
        let resp = self
            .router
            .clone()
            .oneshot(req)
            .await
            .expect("oneshot request");
        let status = resp.status();
        let resp_headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), 16 * 1024 * 1024)
            .await
            .expect("read response body");
        (status, resp_headers, bytes)
    }

    pub async fn request_json(
        &self,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        json_body: Option<&Value>,
    ) -> (StatusCode, HeaderMap, Value) {
        let mut hdrs: Vec<(&str, &str)> = headers.to_vec();
        let body = match json_body {
            Some(v) => {
                if !hdrs
                    .iter()
                    .any(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                {
                    hdrs.push(("content-type", "application/json"));
                }
                Body::from(serde_json::to_vec(v).expect("serialize request json"))
            }
            None => Body::empty(),
        };
        let (status, resp_headers, bytes) = self.request(method, uri, &hdrs, body).await;
        let parsed = serde_json::from_slice::<Value>(&bytes).unwrap_or_else(|e| {
            panic!(
                "expected JSON response for {uri} (status {status}), got '{}': {e}",
                String::from_utf8_lossy(&bytes)
            )
        });
        (status, resp_headers, parsed)
    }

    pub async fn create_and_pair_device(
        &self,
        device_id: &str,
        jid: &str,
        push_name: &str,
    ) -> Arc<MockDeviceClient> {
        self.device_manager
            .create_device(CreateDeviceRequest {
                device_id: Some(device_id.to_string()),
                display_name: Some(push_name.to_string()),
                ..Default::default()
            })
            .await
            .expect("create_device");

        // Subscribe to central_event_tx before triggering pairing so we can confirm
        // DevicePaired (and its trailing DeviceConnected) have traversed spawn_event_bridge
        // before returning.
        let mut events_rx = self.device_manager.subscribe_events();

        self.backend
            .simulate_qr_scan(device_id, jid, push_name)
            .await
            .expect("simulate_qr_scan");

        tokio::time::timeout(Duration::from_secs(5), async {
            let mut saw_paired = false;
            let mut saw_connected = false;
            while !(saw_paired && saw_connected) {
                match events_rx.recv().await {
                    Ok(BackendEvent::DevicePaired {
                        device_id: ev_id, ..
                    }) if ev_id == device_id => {
                        saw_paired = true;
                    }
                    Ok(BackendEvent::DeviceConnected {
                        device_id: ev_id, ..
                    }) if ev_id == device_id => {
                        saw_connected = true;
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        panic!("device manager event stream closed while pairing '{device_id}'");
                    }
                }
            }
        })
        .await
        .expect("timed out waiting for DevicePaired/DeviceConnected broadcast");

        let expected_jid = rust_wa_core::domain::normalize_jid(jid).expect("normalize jid");
        wait_until(|| {
            let dm = self.device_manager.clone();
            let id = device_id.to_string();
            let ejid = expected_jid.clone();
            async move {
                dm.get_device(&id)
                    .await
                    .map(|d| d.is_logged_in && d.jid == ejid)
                    .unwrap_or(false)
            }
        })
        .await;

        self.backend
            .get_device(device_id)
            .await
            .expect("mock device client")
    }

    pub async fn spawn_tcp_server(&self) -> (SocketAddr, oneshot::Sender<()>, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind ephemeral port");
        let addr = listener.local_addr().expect("local addr");
        let app = self.router.clone();
        let (tx, rx) = oneshot::channel::<()>();
        let handle = tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async {
                    let _ = rx.await;
                })
                .await;
        });
        (addr, tx, handle)
    }
}

impl Drop for TestHarness {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.storage_dir);
    }
}

pub fn basic_auth_header(user: &str, pass: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{pass}"));
    format!("Basic {token}")
}

pub enum MultipartPart<'a> {
    Text {
        name: &'a str,
        value: &'a str,
    },
    File {
        name: &'a str,
        filename: &'a str,
        content_type: &'a str,
        bytes: &'a [u8],
    },
}

pub fn build_multipart_body(boundary: &str, parts: &[MultipartPart<'_>]) -> (String, Bytes) {
    let mut buf = Vec::new();
    for part in parts {
        buf.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        match part {
            MultipartPart::Text { name, value } => {
                buf.extend_from_slice(
                    format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n").as_bytes(),
                );
                buf.extend_from_slice(value.as_bytes());
                buf.extend_from_slice(b"\r\n");
            }
            MultipartPart::File {
                name,
                filename,
                content_type,
                bytes,
            } => {
                buf.extend_from_slice(
                    format!(
                        "Content-Disposition: form-data; name=\"{name}\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
                    )
                    .as_bytes(),
                );
                buf.extend_from_slice(bytes);
                buf.extend_from_slice(b"\r\n");
            }
        }
    }
    buf.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    (
        format!("multipart/form-data; boundary={boundary}"),
        Bytes::from(buf),
    )
}

pub async fn wait_until<F, Fut>(mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..100 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("condition was not satisfied within timeout");
}

pub struct TestWsClient {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl TestWsClient {
    pub async fn connect(
        addr: SocketAddr,
        path_and_query: &str,
        extra_headers: &[(&str, &str)],
    ) -> Result<Self, (u16, String)> {
        let mut stream = TcpStream::connect(addr)
            .await
            .map_err(|e| (0u16, format!("tcp connect failed: {e}")))?;

        let mut req = format!(
            "GET {path_and_query} HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Version: 13\r\n"
        );
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");

        stream
            .write_all(req.as_bytes())
            .await
            .map_err(|e| (0u16, format!("ws write failed: {e}")))?;

        let mut raw = Vec::new();
        let header_end = loop {
            let mut tmp = [0u8; 1024];
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| (0u16, format!("ws read failed: {e}")))?;
            if n == 0 {
                return Err((0u16, "unexpected EOF during websocket handshake".to_string()));
            }
            raw.extend_from_slice(&tmp[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };

        let header_str = String::from_utf8_lossy(&raw[..header_end]).to_string();
        let status_line = header_str.lines().next().unwrap_or("");
        let status_code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);

        if status_code != 101 {
            return Err((status_code, header_str));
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

    pub async fn read_text_frame(&mut self, timeout_dur: Duration) -> String {
        tokio::time::timeout(timeout_dur, async {
            loop {
                while self.buf.len() < 2 {
                    self.read_more().await;
                }
                let b0 = self.buf[0];
                let b1 = self.buf[1];
                let opcode = b0 & 0x0f;
                let masked = (b1 & 0x80) != 0;
                assert!(!masked, "server websocket frames must not be masked");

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
                    let mut arr = [0u8; 8];
                    arr.copy_from_slice(&self.buf[idx..idx + 8]);
                    idx += 8;
                    u64::from_be_bytes(arr) as usize
                };

                while self.buf.len() < idx + payload_len {
                    self.read_more().await;
                }
                let payload = self.buf[idx..idx + payload_len].to_vec();
                self.buf.drain(..idx + payload_len);

                if opcode == 0x9 {
                    // Ping -> send masked Pong
                    let mut pong = vec![0x8A, 0x80, 0x00, 0x00, 0x00, 0x00];
                    if payload.len() <= 125 {
                        pong[1] = 0x80 | (payload.len() as u8);
                        pong.extend_from_slice(&payload);
                    }
                    let _ = self.stream.write_all(&pong).await;
                    continue;
                }
                if opcode == 0x1 {
                    return String::from_utf8(payload).expect("utf-8 ws text frame");
                }
            }
        })
        .await
        .expect("timed out waiting for websocket text frame")
    }

    async fn read_more(&mut self) {
        let mut tmp = [0u8; 4096];
        let n = self
            .stream
            .read(&mut tmp)
            .await
            .expect("read from ws socket");
        assert!(n > 0, "websocket closed unexpectedly");
        self.buf.extend_from_slice(&tmp[..n]);
    }
}

pub fn header_map(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        map.insert(
            HeaderName::from_bytes(k.as_bytes()).unwrap(),
            HeaderValue::from_str(v).unwrap(),
        );
    }
    map
}

pub fn parse_json_map(val: &Value) -> &serde_json::Map<String, Value> {
    val.as_object().expect("json object")
}

pub fn make_dummy_headers<'a>(pairs: &'a [(&'a str, &'a str)]) -> HashMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}
