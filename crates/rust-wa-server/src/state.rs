use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rust_wa_core::config::Config;
use rust_wa_whatsapp::DeviceManager;
use rust_wa_workers::{BlastWorker, ScheduleWorker, WebhookDispatcher, WsHub};
use sqlx::SqlitePool;

#[derive(Debug, Default)]
pub struct AppMetricsCounters {
    pub http_requests_total: AtomicU64,
    pub http_errors_total: AtomicU64,
    pub messages_sent_total: AtomicU64,
    pub media_downloads_total: AtomicU64,
}

impl AppMetricsCounters {
    pub fn inc_http_request(&self) {
        self.http_requests_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_http_error(&self) {
        self.http_errors_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_message_sent(&self) {
        self.messages_sent_total.fetch_add(1, Ordering::Relaxed);
    }

    pub fn inc_media_download(&self) {
        self.media_downloads_total.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub pool: SqlitePool,
    pub device_manager: DeviceManager,
    pub ws_hub: WsHub,
    pub webhook_dispatcher: WebhookDispatcher,
    pub blast_worker: BlastWorker,
    pub schedule_worker: ScheduleWorker,
    pub http_client: reqwest::Client,
    pub start_time: Instant,
    pub metrics: Arc<AppMetricsCounters>,
}

impl AppState {
    pub fn new(
        config: Arc<Config>,
        pool: SqlitePool,
        device_manager: DeviceManager,
        ws_hub: WsHub,
        webhook_dispatcher: WebhookDispatcher,
        blast_worker: BlastWorker,
        schedule_worker: ScheduleWorker,
    ) -> Self {
        let http_client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            config,
            pool,
            device_manager,
            ws_hub,
            webhook_dispatcher,
            blast_worker,
            schedule_worker,
            http_client,
            start_time: Instant::now(),
            metrics: Arc::new(AppMetricsCounters::default()),
        }
    }

    pub fn from_manager(config: Arc<Config>, pool: SqlitePool, device_manager: DeviceManager) -> Self {
        let ws_hub = WsHub::new();
        let webhook_dispatcher = WebhookDispatcher::new(pool.clone(), Arc::clone(&config));
        let blast_worker = BlastWorker::new(pool.clone(), Arc::clone(&config), device_manager.clone());
        let schedule_worker =
            ScheduleWorker::new(pool.clone(), Arc::clone(&config), device_manager.clone());

        Self::new(
            config,
            pool,
            device_manager,
            ws_hub,
            webhook_dispatcher,
            blast_worker,
            schedule_worker,
        )
    }
}
