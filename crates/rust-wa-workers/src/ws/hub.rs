use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::ws::{Message, WebSocket};
use rust_wa_core::domain::{BackendEvent, WebhookEnvelope};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, broadcast, watch};
use tokio::task::JoinHandle;
use tracing::{debug, warn};
use utoipa::ToSchema;
use uuid::Uuid;

pub const DEFAULT_WS_TICKET_TTL_SECS: u64 = 60;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WsTicket {
    pub ticket: String,
    pub expires_in_secs: u64,
}

/// WebSocket event fanout hub & single-use 60s ticket store for `/ws` and `/ws/ticket`.
#[derive(Clone)]
pub struct WsHub {
    tx: broadcast::Sender<Arc<WebhookEnvelope>>,
    tickets: Arc<RwLock<HashMap<String, Instant>>>,
    ticket_ttl: Duration,
}

impl Default for WsHub {
    fn default() -> Self {
        Self::new()
    }
}

impl WsHub {
    pub fn new() -> Self {
        Self::with_ticket_ttl(Duration::from_secs(DEFAULT_WS_TICKET_TTL_SECS))
    }

    pub fn with_ticket_ttl(ticket_ttl: Duration) -> Self {
        let (tx, _) = broadcast::channel(2048);
        Self {
            tx,
            tickets: Arc::new(RwLock::new(HashMap::new())),
            ticket_ttl,
        }
    }

    /// Issue a single-use short-lived WebSocket authentication ticket (`POST /ws/ticket`).
    pub async fn issue_ticket(&self) -> WsTicket {
        let now = Instant::now();
        let token = format!(
            "wst_{}_{}",
            Uuid::new_v4().simple(),
            Uuid::new_v4().simple()
        );
        let expires_at = now + self.ticket_ttl;

        let mut guard = self.tickets.write().await;
        guard.retain(|_, exp| *exp > now);
        guard.insert(token.clone(), expires_at);

        WsTicket {
            ticket: token,
            expires_in_secs: self.ticket_ttl.as_secs().max(1),
        }
    }

    /// Atomically consume a WebSocket ticket; returns `true` only once and only before expiry.
    pub async fn consume_ticket(&self, token: &str) -> bool {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return false;
        }
        let now = Instant::now();
        let mut guard = self.tickets.write().await;
        guard.retain(|_, exp| *exp > now);
        match guard.remove(trimmed) {
            Some(exp) => exp > now,
            None => false,
        }
    }

    /// Subscribe to formatted [`WebhookEnvelope`] events (including `device.qr` & `device.pair_code`).
    pub fn subscribe(&self) -> broadcast::Receiver<Arc<WebhookEnvelope>> {
        self.tx.subscribe()
    }

    /// Publish a [`BackendEvent`] directly into the WebSocket broadcast hub.
    pub fn publish_event(&self, event: &BackendEvent) {
        let envelope = Arc::new(event.to_envelope());
        let _ = self.tx.send(envelope);
    }

    /// Spawn a background task forwarding `DeviceManager::subscribe_events()` into [`WsHub`].
    pub fn spawn(
        &self,
        event_rx: broadcast::Receiver<BackendEvent>,
    ) -> (JoinHandle<()>, watch::Sender<bool>) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let hub = self.clone();
        let handle = tokio::spawn(async move {
            hub.run(event_rx, shutdown_rx).await;
        });
        (handle, shutdown_tx)
    }

    /// Run the `BackendEvent` -> `WsHub` fanout loop until channel closure or shutdown.
    pub async fn run(
        &self,
        mut event_rx: broadcast::Receiver<BackendEvent>,
        mut shutdown: watch::Receiver<bool>,
    ) {
        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                recv = event_rx.recv() => {
                    match recv {
                        Ok(event) => {
                            self.publish_event(&event);
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!(skipped = skipped, "WsHub lagged behind DeviceManager event broadcast");
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            debug!("WsHub source event channel closed");
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Drive an Axum [`WebSocket`] connection, streaming JSON [`WebhookEnvelope`] frames
    /// filtered by optional `device_id`.
    pub async fn handle_socket(&self, mut socket: WebSocket, device_id: Option<String>) {
        let filter_device = device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let mut rx = self.subscribe();

        loop {
            tokio::select! {
                incoming = socket.recv() => {
                    match incoming {
                        Some(Ok(Message::Ping(payload))) => {
                            if socket.send(Message::Pong(payload)).await.is_err() {
                                break;
                            }
                        }
                        Some(Ok(Message::Close(_))) | None => {
                            break;
                        }
                        Some(Ok(_)) => {}
                        Some(Err(err)) => {
                            debug!(error = %err, "WebSocket receive error");
                            break;
                        }
                    }
                }
                ev = rx.recv() => {
                    match ev {
                        Ok(envelope) => {
                            if let Some(ref target) = filter_device
                                && envelope.device_id != *target
                            {
                                continue;
                            }
                            match serde_json::to_string(&*envelope) {
                                Ok(json) => {
                                    if socket.send(Message::Text(json.into())).await.is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    warn!(error = %err, "failed to serialize WS envelope");
                                }
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!(skipped = skipped, "WebSocket client lagged");
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            break;
                        }
                    }
                }
            }
        }
    }
}
