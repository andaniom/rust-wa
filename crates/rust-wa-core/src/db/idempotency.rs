use chrono::{Duration, Utc};
use sqlx::{Row, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::error::AppError;

pub struct IdempotencyRepo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdempotencyReserveResult {
    Acquired,
    Replay(String),
    InFlight,
}

impl IdempotencyRepo {
    /// Atomically check or reserve an idempotency key (`INSERT ... ON CONFLICT DO NOTHING`).
    /// Expired rows are pruned on collision and re-acquired.
    pub async fn check_and_reserve(
        pool: &SqlitePool,
        scope: &str,
        key: &str,
        target_hash: &str,
        ttl_secs: i64,
    ) -> Result<IdempotencyReserveResult, AppError> {
        let now_dt = Utc::now();
        let now = now_dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let expires_at = (now_dt + Duration::seconds(ttl_secs.max(60)))
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, true);

        let mut tx = begin_immediate(pool).await?;

        let inserted = sqlx::query(
            r#"
            INSERT INTO idempotency_keys (
                scope, key, target_hash, response_json, expires_at, created_at
            ) VALUES (?, ?, ?, '', ?, ?)
            ON CONFLICT(scope, key) DO NOTHING
            "#,
        )
        .bind(scope)
        .bind(key)
        .bind(target_hash)
        .bind(&expires_at)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        if inserted.rows_affected() == 1 {
            tx.commit().await?;
            return Ok(IdempotencyReserveResult::Acquired);
        }

        // Check existing entry inside the same immediate transaction
        let existing = sqlx::query(
            r#"
            SELECT target_hash, response_json, expires_at
            FROM idempotency_keys
            WHERE scope = ? AND key = ?
            "#,
        )
        .bind(scope)
        .bind(key)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(row) = existing else {
            let retry = sqlx::query(
                r#"
                INSERT INTO idempotency_keys (
                    scope, key, target_hash, response_json, expires_at, created_at
                ) VALUES (?, ?, ?, '', ?, ?)
                ON CONFLICT(scope, key) DO NOTHING
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(target_hash)
            .bind(&expires_at)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            if retry.rows_affected() == 1 {
                tx.commit().await?;
                return Ok(IdempotencyReserveResult::Acquired);
            }
            tx.rollback().await?;
            return Ok(IdempotencyReserveResult::InFlight);
        };

        let existing_expires: String = row.try_get("expires_at")?;
        if existing_expires <= now {
            sqlx::query(
                "DELETE FROM idempotency_keys WHERE scope = ? AND key = ? AND expires_at <= ?",
            )
            .bind(scope)
            .bind(key)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            let reacquire = sqlx::query(
                r#"
                INSERT INTO idempotency_keys (
                    scope, key, target_hash, response_json, expires_at, created_at
                ) VALUES (?, ?, ?, '', ?, ?)
                ON CONFLICT(scope, key) DO NOTHING
                "#,
            )
            .bind(scope)
            .bind(key)
            .bind(target_hash)
            .bind(&expires_at)
            .bind(&now)
            .execute(&mut *tx)
            .await?;

            if reacquire.rows_affected() == 1 {
                tx.commit().await?;
                return Ok(IdempotencyReserveResult::Acquired);
            }
            tx.rollback().await?;
            return Ok(IdempotencyReserveResult::InFlight);
        }

        let existing_hash: String = row.try_get("target_hash")?;
        if existing_hash != target_hash {
            tx.rollback().await?;
            return Err(AppError::IdempotencyKeyReused);
        }

        let response_json: String = row.try_get("response_json")?;
        tx.rollback().await?;
        if response_json.is_empty() {
            Ok(IdempotencyReserveResult::InFlight)
        } else {
            Ok(IdempotencyReserveResult::Replay(response_json))
        }
    }

    pub async fn store_response(
        pool: &SqlitePool,
        scope: &str,
        key: &str,
        response_json: &str,
    ) -> Result<(), AppError> {
        sqlx::query("UPDATE idempotency_keys SET response_json = ? WHERE scope = ? AND key = ?")
            .bind(response_json)
            .bind(scope)
            .bind(key)
            .execute(pool)
            .await?;
        Ok(())
    }

    pub async fn release(pool: &SqlitePool, scope: &str, key: &str) -> Result<(), AppError> {
        sqlx::query(
            "DELETE FROM idempotency_keys WHERE scope = ? AND key = ? AND response_json = ''",
        )
        .bind(scope)
        .bind(key)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn prune_expired(pool: &SqlitePool) -> Result<u64, AppError> {
        let now = now_rfc3339();
        let res = sqlx::query("DELETE FROM idempotency_keys WHERE expires_at <= ?")
            .bind(&now)
            .execute(pool)
            .await?;
        Ok(res.rows_affected())
    }
}
