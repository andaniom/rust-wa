use std::fmt::Write;
use std::sync::atomic::Ordering;

use axum::extract::State;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use rust_wa_core::db::blasts::BlastRepo;
use rust_wa_core::db::devices::DeviceRepo;
use rust_wa_core::db::messages::MessageRepo;
use rust_wa_core::db::webhooks::WebhookRepo;
use rust_wa_core::domain::ApiResponse;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::api::response::{ApiJson, ApiResult};
use crate::state::AppState;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
    pub uptime_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppInfoResponse {
    pub version: String,
    pub blast_sends: bool,
    pub max_file_size: usize,
    pub devices_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct DeviceMetricsSummary {
    pub total: usize,
    pub connected: usize,
    pub logged_in: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct MessageMetricsSummary {
    pub total: i64,
    pub sent: i64,
    pub received: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WebhookMetricsSummary {
    pub pending: i64,
    pub delivered: i64,
    pub failed: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct BlastMetricsSummary {
    pub active: i64,
    pub queued: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AppMetricsResponse {
    pub uptime_secs: u64,
    pub devices: DeviceMetricsSummary,
    pub messages: MessageMetricsSummary,
    pub webhooks: WebhookMetricsSummary,
    pub blasts: BlastMetricsSummary,
    pub media_downloads_total: u64,
    pub memory_bytes: u64,
}

#[utoipa::path(
    get,
    path = "/health",
    tag = "Health & Meta",
    responses(
        (status = 200, description = "Service health status", body = inline(ApiResponse<HealthResponse>))
    )
)]
pub async fn health(State(state): State<AppState>) -> ApiResult<HealthResponse> {
    Ok(ApiJson::ok(
        "ok",
        HealthResponse {
            status: "ok".to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            uptime_secs: state.start_time.elapsed().as_secs(),
        },
    ))
}

#[utoipa::path(
    get,
    path = "/app/info",
    tag = "Health & Meta",
    security(("basic_auth" = [])),
    responses(
        (status = 200, description = "Application metadata", body = inline(ApiResponse<AppInfoResponse>))
    )
)]
pub async fn app_info(State(state): State<AppState>) -> ApiResult<AppInfoResponse> {
    let devices_count = DeviceRepo::count(&state.pool).await?;
    Ok(ApiJson::ok(
        "application info",
        AppInfoResponse {
            version: env!("CARGO_PKG_VERSION").to_string(),
            blast_sends: true,
            max_file_size: state.config.max_file_size,
            devices_count,
        },
    ))
}

#[utoipa::path(
    get,
    path = "/app/metrics",
    tag = "Health & Meta",
    security(("basic_auth" = [])),
    responses(
        (status = 200, description = "Structured JSON metrics", body = inline(ApiResponse<AppMetricsResponse>))
    )
)]
pub async fn app_metrics(State(state): State<AppState>) -> ApiResult<AppMetricsResponse> {
    let devices = state.device_manager.list_devices().await?;
    let total_devices = devices.len();
    let connected_devices = devices.iter().filter(|d| d.is_connected).count();
    let logged_in_devices = devices.iter().filter(|d| d.is_logged_in).count();

    let msg_stats = MessageRepo::stats(&state.pool).await?;
    let wh_stats = WebhookRepo::stats(&state.pool).await?;
    let blast_stats = BlastRepo::stats(&state.pool).await?;
    let media_downloads_total = state.metrics.media_downloads_total.load(Ordering::Relaxed);
    let memory_bytes = current_process_rss_bytes().await;

    Ok(ApiJson::ok(
        "application metrics",
        AppMetricsResponse {
            uptime_secs: state.start_time.elapsed().as_secs(),
            devices: DeviceMetricsSummary {
                total: total_devices,
                connected: connected_devices,
                logged_in: logged_in_devices,
            },
            messages: MessageMetricsSummary {
                total: msg_stats.total,
                sent: msg_stats.sent,
                received: msg_stats.received,
            },
            webhooks: WebhookMetricsSummary {
                pending: wh_stats.pending,
                delivered: wh_stats.delivered,
                failed: wh_stats.failed,
            },
            blasts: BlastMetricsSummary {
                active: blast_stats.active,
                queued: blast_stats.queued,
            },
            media_downloads_total,
            memory_bytes,
        },
    ))
}

#[utoipa::path(
    get,
    path = "/metrics",
    tag = "Health & Meta",
    security(("basic_auth" = [])),
    responses(
        (status = 200, description = "Prometheus text format metrics", content_type = "text/plain")
    )
)]
pub async fn prometheus_metrics(State(state): State<AppState>) -> Result<Response, crate::api::response::ApiErrorResponse> {
    let devices = state.device_manager.list_devices().await?;
    let msg_stats = MessageRepo::stats(&state.pool).await?;
    let wh_stats = WebhookRepo::stats(&state.pool).await?;
    let blast_stats = BlastRepo::stats(&state.pool).await?;
    let uptime = state.start_time.elapsed().as_secs();
    let rss = current_process_rss_bytes().await;
    let http_reqs = state.metrics.http_requests_total.load(Ordering::Relaxed);
    let http_errs = state.metrics.http_errors_total.load(Ordering::Relaxed);
    let sent_counter = state.metrics.messages_sent_total.load(Ordering::Relaxed);
    let media_downloads = state.metrics.media_downloads_total.load(Ordering::Relaxed);

    let mut out = String::with_capacity(2048);
    let _ = writeln!(out, "# HELP rustwa_uptime_seconds Process uptime in seconds");
    let _ = writeln!(out, "# TYPE rustwa_uptime_seconds gauge");
    let _ = writeln!(out, "rustwa_uptime_seconds {uptime}");

    let _ = writeln!(out, "# HELP rustwa_devices_total Total registered device slots");
    let _ = writeln!(out, "# TYPE rustwa_devices_total gauge");
    let _ = writeln!(out, "rustwa_devices_total {}", devices.len());

    let _ = writeln!(out, "# HELP rustwa_device_connected Whether a device slot is currently connected");
    let _ = writeln!(out, "# TYPE rustwa_device_connected gauge");
    for d in &devices {
        let escaped_id = escape_prom_label(&d.device_id);
        let _ = writeln!(
            out,
            "rustwa_device_connected{{device_id=\"{escaped_id}\"}} {}",
            u8::from(d.is_connected)
        );
    }

    let _ = writeln!(out, "# HELP rustwa_devices_logged_in Total logged-in device slots");
    let _ = writeln!(out, "# TYPE rustwa_devices_logged_in gauge");
    let _ = writeln!(
        out,
        "rustwa_devices_logged_in {}",
        devices.iter().filter(|d| d.is_logged_in).count()
    );

    let _ = writeln!(out, "# HELP rustwa_messages_total Total stored messages in SQLite");
    let _ = writeln!(out, "# TYPE rustwa_messages_total gauge");
    let _ = writeln!(out, "rustwa_messages_total {}", msg_stats.total);

    let _ = writeln!(out, "# HELP rustwa_messages_sent_total Total outgoing messages sent");
    let _ = writeln!(out, "# TYPE rustwa_messages_sent_total counter");
    let _ = writeln!(
        out,
        "rustwa_messages_sent_total {}",
        (msg_stats.sent as u64).max(sent_counter)
    );

    let _ = writeln!(out, "# HELP rustwa_messages_received_total Total incoming messages received");
    let _ = writeln!(out, "# TYPE rustwa_messages_received_total counter");
    let _ = writeln!(out, "rustwa_messages_received_total {}", msg_stats.received);

    let _ = writeln!(out, "# HELP rustwa_webhook_deliveries_total Webhook deliveries by status");
    let _ = writeln!(out, "# TYPE rustwa_webhook_deliveries_total gauge");
    let _ = writeln!(out, "rustwa_webhook_deliveries_total{{status=\"pending\"}} {}", wh_stats.pending);
    let _ = writeln!(out, "rustwa_webhook_deliveries_total{{status=\"delivered\"}} {}", wh_stats.delivered);
    let _ = writeln!(out, "rustwa_webhook_deliveries_total{{status=\"failed\"}} {}", wh_stats.failed);

    let _ = writeln!(out, "# HELP rustwa_blasts_total Blast campaigns by active/queued status");
    let _ = writeln!(out, "# TYPE rustwa_blasts_total gauge");
    let _ = writeln!(out, "rustwa_blasts_total{{status=\"running\"}} {}", blast_stats.active);
    let _ = writeln!(out, "rustwa_blasts_total{{status=\"queued\"}} {}", blast_stats.queued);

    let _ = writeln!(out, "# HELP rustwa_http_requests_total Total HTTP requests handled");
    let _ = writeln!(out, "# TYPE rustwa_http_requests_total counter");
    let _ = writeln!(out, "rustwa_http_requests_total {http_reqs}");

    let _ = writeln!(out, "# HELP rustwa_http_errors_total Total HTTP 4xx/5xx responses");
    let _ = writeln!(out, "# TYPE rustwa_http_errors_total counter");
    let _ = writeln!(out, "rustwa_http_errors_total {http_errs}");

    let _ = writeln!(out, "# HELP rustwa_media_downloads_total Total media downloads served");
    let _ = writeln!(out, "# TYPE rustwa_media_downloads_total counter");
    let _ = writeln!(out, "rustwa_media_downloads_total {media_downloads}");

    let _ = writeln!(out, "# HELP rustwa_memory_bytes Process resident set size in bytes");
    let _ = writeln!(out, "# TYPE rustwa_memory_bytes gauge");
    let _ = writeln!(out, "rustwa_memory_bytes {rss}");

    let mut resp = (StatusCode::OK, out).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    Ok(resp)
}

fn escape_prom_label(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
}

async fn current_process_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = tokio::fs::read_to_string("/proc/self/statm").await
            && let Some(rss_pages) = statm.split_whitespace().nth(1)
            && let Ok(pages) = rss_pages.parse::<u64>()
        {
            return pages.saturating_mul(4096);
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(rss) = tokio::task::spawn_blocking(|| {
            if let Ok(output) = std::process::Command::new("ps")
                .args(["-o", "rss=", "-p", &std::process::id().to_string()])
                .output()
                && output.status.success()
                && let Ok(text) = std::str::from_utf8(&output.stdout)
                && let Ok(kb) = text.trim().parse::<u64>()
            {
                return kb.saturating_mul(1024);
            }
            0
        })
        .await
        {
            return rss;
        }
    }
    0
}
