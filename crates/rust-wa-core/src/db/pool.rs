use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use sqlx::{Sqlite, SqlitePool, Transaction};

use crate::error::AppError;

pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

pub fn format_rfc3339_utc(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub fn now_rfc3339() -> String {
    format_rfc3339_utc(Utc::now())
}

/// Begin an immediate SQLite transaction (`BEGIN IMMEDIATE`) so concurrent WAL writers
/// wait up to `busy_timeout` up front instead of hitting `SQLITE_BUSY` on read->write lock upgrade.
pub async fn begin_immediate(pool: &SqlitePool) -> Result<Transaction<'static, Sqlite>, AppError> {
    pool.begin_with("BEGIN IMMEDIATE")
        .await
        .map_err(AppError::from)
}

/// Create a bounded `SqlitePool` with WAL, foreign_keys=ON, busy_timeout=5000ms, synchronous=NORMAL,
/// and run embedded SQLx migrations.
pub async fn create_pool(database_target: &str) -> Result<SqlitePool, AppError> {
    let trimmed = database_target.trim();
    let is_memory = trimmed == ":memory:" || trimmed == "sqlite::memory:";

    let mut opts = if trimmed.starts_with("sqlite:") {
        SqliteConnectOptions::from_str(trimmed)
            .map_err(|e| AppError::InvalidRequest(format!("invalid sqlite url '{trimmed}': {e}")))?
    } else {
        SqliteConnectOptions::new().filename(trimmed)
    };

    if !is_memory {
        let file_path = trimmed
            .strip_prefix("sqlite://")
            .or_else(|| trimmed.strip_prefix("sqlite:"))
            .unwrap_or(trimmed);
        let file_path = file_path.split('?').next().unwrap_or(file_path);
        if let Some(parent) = Path::new(file_path).parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
    }

    opts = opts
        .create_if_missing(true)
        .journal_mode(if is_memory {
            SqliteJournalMode::Memory
        } else {
            SqliteJournalMode::Wal
        })
        .foreign_keys(true)
        .busy_timeout(Duration::from_millis(5000))
        .synchronous(SqliteSynchronous::Normal);

    let max_conns = if is_memory { 1 } else { 8 };
    let pool = SqlitePoolOptions::new()
        .max_connections(max_conns)
        .connect_with(opts)
        .await
        .map_err(|e| AppError::Internal(format!("failed to connect sqlite pool: {e}")))?;

    MIGRATOR
        .run(&pool)
        .await
        .map_err(|e| AppError::Internal(format!("failed to run sqlite migrations: {e}")))?;

    Ok(pool)
}

/// Create an isolated in-memory SQLite pool with all migrations applied (ideal for tests).
pub async fn create_in_memory_pool() -> Result<SqlitePool, AppError> {
    create_pool(":memory:").await
}
