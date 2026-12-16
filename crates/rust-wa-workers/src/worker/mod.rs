pub mod blast;
pub mod csv_template;
pub mod schedule;

use std::time::Duration;

use rust_wa_core::db::idempotency::IdempotencyRepo;
use rust_wa_core::error::AppError;
use sqlx::SqlitePool;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{debug, info, warn};

pub use blast::{
    BlastAsset, BlastWorker, BlastWorkerConfig, compute_blast_cooldown_duration,
};
pub use csv_template::{
    ParsedBlastCsv, compute_device_sender_ref, device_account_key, extract_template_variables,
    parse_and_render_blast_csv, render_template, validate_utf8_no_nul, verify_sender_ref,
};
pub use schedule::{
    DEFAULT_SCHEDULE_POLL_INTERVAL_SECS, DEFAULT_SCHEDULE_RETRY_BACKOFF_SECS,
    MAX_SCHEDULE_ATTEMPTS, ScheduleWorker, ScheduleWorkerConfig, ScheduledMediaPayload,
    ScheduledTextPayload, compute_next_occurrence, days_in_month, parse_scheduled_at_utc,
    parse_timezone, resolve_local_datetime,
};

pub const DEFAULT_IDEMPOTENCY_PRUNE_INTERVAL_SECS: u64 = 15 * 60;

/// Periodic background pruner for expired `idempotency_keys` rows.
#[derive(Clone)]
pub struct IdempotencyPruner {
    pool: SqlitePool,
    interval: Duration,
}

impl IdempotencyPruner {
    pub fn new(pool: SqlitePool) -> Self {
        Self::with_interval(
            pool,
            Duration::from_secs(DEFAULT_IDEMPOTENCY_PRUNE_INTERVAL_SECS),
        )
    }

    pub fn with_interval(pool: SqlitePool, interval: Duration) -> Self {
        Self { pool, interval }
    }

    pub async fn prune_once(&self) -> Result<u64, AppError> {
        IdempotencyRepo::prune_expired(&self.pool).await
    }

    pub fn spawn(&self) -> (JoinHandle<()>, watch::Sender<bool>) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let pruner = self.clone();
        let handle = tokio::spawn(async move {
            pruner.run(shutdown_rx).await;
        });
        (handle, shutdown_tx)
    }

    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        info!("IdempotencyPruner started");
        let mut ticker = tokio::time::interval(self.interval);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        info!("IdempotencyPruner shutting down");
                        break;
                    }
                }
                _ = ticker.tick() => {
                    match self.prune_once().await {
                        Ok(pruned) if pruned > 0 => {
                            debug!(pruned = pruned, "pruned expired idempotency keys");
                        }
                        Ok(_) => {}
                        Err(err) => {
                            warn!(error = %err, "idempotency key prune failed");
                        }
                    }
                }
            }
        }
    }
}
