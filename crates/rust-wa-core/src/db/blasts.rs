use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::domain::{
    BlastListFilter, BlastRecipientRecord, BlastRecipientStatus, BlastRecord, BlastStatus,
    ClaimedBlastRecipient, CreateBlastInput, Paginated, PaginationQuery,
};
use crate::error::AppError;

pub struct BlastRepo;

#[derive(Debug, Clone)]
pub enum RecipientFinishOutcome {
    Sent { message_id: String, sent_at: String },
    Failed { error: String },
    Unknown { error: String },
    Cancelled,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct BlastStats {
    pub active: i64,
    pub queued: i64,
}

fn map_blast_row(row: &sqlx::sqlite::SqliteRow) -> Result<BlastRecord, sqlx::Error> {
    Ok(BlastRecord {
        id: row.try_get("id")?,
        device_id: row.try_get("device_id")?,
        account: row.try_get("account")?,
        name: row.try_get("name")?,
        message_type: row.try_get("message_type")?,
        asset_json: row.try_get("asset_json")?,
        request_hash: row.try_get("request_hash")?,
        interval_seconds: row.try_get("interval_seconds")?,
        scheduled_at: row.try_get("scheduled_at")?,
        status: row.try_get("status")?,
        last_error: row.try_get("last_error")?,
        pending: row.try_get("pending")?,
        sending: row.try_get("sending")?,
        sent: row.try_get("sent")?,
        failed: row.try_get("failed")?,
        unknown: row.try_get("unknown")?,
        cancelled: row.try_get("cancelled")?,
        idempotency_key: row.try_get("idempotency_key")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

fn map_recipient_row(row: &sqlx::sqlite::SqliteRow) -> Result<BlastRecipientRecord, sqlx::Error> {
    Ok(BlastRecipientRecord {
        blast_id: row.try_get("blast_id")?,
        row_num: row.try_get("row_num")?,
        phone: row.try_get("phone")?,
        resolved_jid: row.try_get("resolved_jid")?,
        message: row.try_get("message")?,
        status: row.try_get("status")?,
        message_id: row.try_get("message_id")?,
        last_error: row.try_get("last_error")?,
        sent_at: row.try_get("sent_at")?,
    })
}

impl BlastRepo {
    pub async fn create(
        pool: &SqlitePool,
        input: CreateBlastInput,
    ) -> Result<BlastRecord, AppError> {
        if !(2..=60).contains(&input.interval_seconds) {
            return Err(AppError::InvalidRequest(
                "interval_seconds must be between 2 and 60".to_string(),
            ));
        }
        if input.recipients.is_empty() {
            return Err(AppError::InvalidRequest(
                "blast must contain at least one recipient".to_string(),
            ));
        }

        let now = now_rfc3339();
        let pending_count = input.recipients.len() as i64;

        let mut tx = begin_immediate(pool).await?;

        sqlx::query(
            r#"
            INSERT INTO blasts (
                id, device_id, account, name, message_type, asset_json,
                request_hash, interval_seconds, scheduled_at, status, last_error,
                pending, sending, sent, failed, unknown, cancelled,
                idempotency_key, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'queued', '', ?, 0, 0, 0, 0, 0, ?, ?, ?)
            "#,
        )
        .bind(&input.id)
        .bind(&input.device_id)
        .bind(&input.account)
        .bind(&input.name)
        .bind(input.message_type.as_str())
        .bind(&input.asset_json)
        .bind(&input.request_hash)
        .bind(input.interval_seconds)
        .bind(&input.scheduled_at)
        .bind(pending_count)
        .bind(&input.idempotency_key)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        for r in &input.recipients {
            sqlx::query(
                r#"
                INSERT INTO blast_recipients (
                    blast_id, row_num, phone, resolved_jid, message,
                    status, message_id, last_error, sent_at
                ) VALUES (?, ?, ?, ?, ?, 'pending', '', '', NULL)
                "#,
            )
            .bind(&input.id)
            .bind(r.row_num)
            .bind(&r.phone)
            .bind(&r.resolved_jid)
            .bind(&r.message)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Self::get(pool, &input.device_id, &input.id).await
    }

    pub async fn get(
        pool: &SqlitePool,
        device_id: &str,
        blast_id: &str,
    ) -> Result<BlastRecord, AppError> {
        let row = sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(blast_id)
            .fetch_optional(pool)
            .await?;

        match row {
            Some(r) => Ok(map_blast_row(&r)?),
            None => Err(AppError::NotFound(format!("blast '{blast_id}' not found"))),
        }
    }

    pub async fn list(
        pool: &SqlitePool,
        device_id: &str,
        filter: &BlastListFilter,
    ) -> Result<Paginated<BlastRecord>, AppError> {
        let (limit, offset) = PaginationQuery {
            limit: filter.limit,
            offset: filter.offset,
        }
        .normalized(20, 200);

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) AS cnt FROM blasts WHERE device_id = ");
        count_qb.push_bind(device_id.to_string());
        if let Some(st) = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            count_qb.push(" AND status = ");
            count_qb.push_bind(st.to_string());
        }
        let total = count_qb
            .build()
            .fetch_one(pool)
            .await?
            .try_get::<i64, _>("cnt")?;

        let mut qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT * FROM blasts WHERE device_id = ");
        qb.push_bind(device_id.to_string());
        if let Some(st) = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            qb.push(" AND status = ");
            qb.push_bind(st.to_string());
        }
        qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
        qb.push_bind(limit);
        qb.push(" OFFSET ");
        qb.push_bind(offset);

        let rows = qb.build().fetch_all(pool).await?;
        let data = rows
            .iter()
            .map(map_blast_row)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Paginated::new(data, limit, offset, total))
    }

    pub async fn list_recipients(
        pool: &SqlitePool,
        device_id: &str,
        blast_id: &str,
        filter: &BlastListFilter,
    ) -> Result<Paginated<BlastRecipientRecord>, AppError> {
        // Ensure blast belongs to device
        let _ = Self::get(pool, device_id, blast_id).await?;

        let (limit, offset) = PaginationQuery {
            limit: filter.limit,
            offset: filter.offset,
        }
        .normalized(50, 500);

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) AS cnt FROM blast_recipients WHERE blast_id = ");
        count_qb.push_bind(blast_id.to_string());
        if let Some(st) = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            count_qb.push(" AND status = ");
            count_qb.push_bind(st.to_string());
        }
        let total = count_qb
            .build()
            .fetch_one(pool)
            .await?
            .try_get::<i64, _>("cnt")?;

        let mut qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT * FROM blast_recipients WHERE blast_id = ");
        qb.push_bind(blast_id.to_string());
        if let Some(st) = filter
            .status
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            qb.push(" AND status = ");
            qb.push_bind(st.to_string());
        }
        qb.push(" ORDER BY row_num ASC LIMIT ");
        qb.push_bind(limit);
        qb.push(" OFFSET ");
        qb.push_bind(offset);

        let rows = qb.build().fetch_all(pool).await?;
        let data = rows
            .iter()
            .map(map_recipient_row)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Paginated::new(data, limit, offset, total))
    }

    /// Atomically claim the next due blast recipient respecting per-account single-flight lock
    /// (`sending = 1` uniqueness) and `blast_cooldowns`.
    pub async fn claim_next_due(
        pool: &SqlitePool,
        now: &str,
    ) -> Result<Option<ClaimedBlastRecipient>, AppError> {
        let mut tx = begin_immediate(pool).await?;

        let blast_row = sqlx::query(
            r#"
            SELECT b.*
            FROM blasts b
            LEFT JOIN blast_cooldowns c ON c.account = b.account
            WHERE b.status IN ('queued', 'running')
              AND b.scheduled_at <= ?
              AND b.pending > 0
              AND NOT EXISTS (
                  SELECT 1 FROM blasts b2
                  WHERE b2.account = b.account AND b2.sending = 1
              )
              AND NOT EXISTS (
                  SELECT 1 FROM scheduled_sends s2
                  WHERE s2.account = b.account AND s2.status = 'running'
              )
              AND (c.next_at IS NULL OR c.next_at <= ?)
            ORDER BY b.scheduled_at ASC, b.created_at ASC, b.id ASC
            LIMIT 1
            "#,
        )
        .bind(now)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(b_row) = blast_row else {
            tx.rollback().await?;
            return Ok(None);
        };

        let blast = map_blast_row(&b_row)?;

        let rec_row = sqlx::query(
            r#"
            SELECT * FROM blast_recipients
            WHERE blast_id = ? AND status = 'pending'
            ORDER BY row_num ASC
            LIMIT 1
            "#,
        )
        .bind(&blast.id)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(r_row) = rec_row else {
            // Reconcile stale pending count if no pending recipients remain
            sqlx::query(
                r#"
                UPDATE blasts
                SET pending = 0,
                    status = CASE WHEN sending = 0 THEN 'completed' ELSE status END,
                    updated_at = ?
                WHERE id = ?
                "#,
            )
            .bind(now)
            .bind(&blast.id)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(None);
        };

        let mut recipient = map_recipient_row(&r_row)?;

        let rec_update = sqlx::query(
            "UPDATE blast_recipients SET status = 'sending' WHERE blast_id = ? AND row_num = ? AND status = 'pending'",
        )
        .bind(&blast.id)
        .bind(recipient.row_num)
        .execute(&mut *tx)
        .await?;

        if rec_update.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(None);
        }

        let blast_update = sqlx::query(
            r#"
            UPDATE blasts
            SET status = 'running',
                pending = MAX(0, pending - 1),
                sending = sending + 1,
                updated_at = ?
            WHERE id = ?
              AND status IN ('queued', 'running')
              AND pending > 0
              AND sending = 0
            "#,
        )
        .bind(now)
        .bind(&blast.id)
        .execute(&mut *tx)
        .await?;

        if blast_update.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(None);
        }

        let updated_blast_row = sqlx::query("SELECT * FROM blasts WHERE id = ?")
            .bind(&blast.id)
            .fetch_one(&mut *tx)
            .await?;
        let updated_blast = map_blast_row(&updated_blast_row)?;
        recipient.status = BlastRecipientStatus::Sending.as_str().to_string();

        tx.commit().await?;
        Ok(Some(ClaimedBlastRecipient {
            blast: updated_blast,
            recipient,
        }))
    }

    /// Atomically finish a claimed recipient send, update `blasts` counters and status,
    /// and record the account cooldown in a single transaction.
    pub async fn finish_recipient(
        pool: &SqlitePool,
        blast_id: &str,
        row_num: i64,
        account: &str,
        outcome: RecipientFinishOutcome,
        cooldown_until: &str,
    ) -> Result<BlastRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;

        let (rec_status, message_id, last_error, sent_at, d_sent, d_failed, d_unknown, d_cancelled) =
            match outcome {
                RecipientFinishOutcome::Sent {
                    message_id,
                    sent_at,
                } => ("sent", message_id, String::new(), Some(sent_at), 1, 0, 0, 0),
                RecipientFinishOutcome::Failed { error } => {
                    ("failed", String::new(), error, None, 0, 1, 0, 0)
                }
                RecipientFinishOutcome::Unknown { error } => {
                    ("unknown", String::new(), error, None, 0, 0, 1, 0)
                }
                RecipientFinishOutcome::Cancelled => {
                    ("cancelled", String::new(), String::new(), None, 0, 0, 0, 1)
                }
            };

        let rec_res = sqlx::query(
            r#"
            UPDATE blast_recipients
            SET status = ?, message_id = ?, last_error = ?, sent_at = ?
            WHERE blast_id = ? AND row_num = ? AND status = 'sending'
            "#,
        )
        .bind(rec_status)
        .bind(&message_id)
        .bind(&last_error)
        .bind(&sent_at)
        .bind(blast_id)
        .bind(row_num)
        .execute(&mut *tx)
        .await?;

        if rec_res.rows_affected() == 0 {
            let row = sqlx::query("SELECT * FROM blasts WHERE id = ?")
                .bind(blast_id)
                .fetch_one(&mut *tx)
                .await?;
            let current = map_blast_row(&row)?;
            tx.rollback().await?;
            return Ok(current);
        }

        sqlx::query(
            r#"
            UPDATE blasts
            SET sending = MAX(0, sending - 1),
                sent = sent + ?,
                failed = failed + ?,
                unknown = unknown + ?,
                cancelled = cancelled + ?,
                last_error = CASE WHEN ? != '' THEN ? ELSE last_error END,
                status = CASE
                    WHEN status IN ('paused', 'cancelled') THEN status
                    WHEN pending = 0 AND MAX(0, sending - 1) = 0 THEN
                        CASE
                            WHEN (sent + ?) = 0 AND (unknown + ?) = 0 AND (failed + ?) > 0 THEN 'failed'
                            ELSE 'completed'
                        END
                    ELSE status
                END,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(d_sent)
        .bind(d_failed)
        .bind(d_unknown)
        .bind(d_cancelled)
        .bind(&last_error)
        .bind(&last_error)
        .bind(d_sent)
        .bind(d_unknown)
        .bind(d_failed)
        .bind(&now)
        .bind(blast_id)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            r#"
            INSERT INTO blast_cooldowns (account, next_at)
            VALUES (?, ?)
            ON CONFLICT(account) DO UPDATE SET
                next_at = CASE WHEN excluded.next_at > blast_cooldowns.next_at THEN excluded.next_at ELSE blast_cooldowns.next_at END
            "#,
        )
        .bind(account)
        .bind(cooldown_until)
        .execute(&mut *tx)
        .await?;

        let row = sqlx::query("SELECT * FROM blasts WHERE id = ?")
            .bind(blast_id)
            .fetch_one(&mut *tx)
            .await?;
        let updated = map_blast_row(&row)?;

        tx.commit().await?;
        Ok(updated)
    }

    pub async fn pause(
        pool: &SqlitePool,
        device_id: &str,
        blast_id: &str,
    ) -> Result<BlastRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(blast_id)
            .fetch_optional(&mut *tx)
            .await?;
        let current = match row {
            Some(r) => map_blast_row(&r)?,
            None => return Err(AppError::NotFound(format!("blast '{blast_id}' not found"))),
        };
        match BlastStatus::parse(&current.status) {
            Some(BlastStatus::Queued | BlastStatus::Running) => {
                sqlx::query(
                    "UPDATE blasts SET status = 'paused', updated_at = ? WHERE id = ? AND device_id = ?",
                )
                .bind(&now)
                .bind(blast_id)
                .bind(device_id)
                .execute(&mut *tx)
                .await?;
                let updated_row =
                    sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
                        .bind(device_id)
                        .bind(blast_id)
                        .fetch_one(&mut *tx)
                        .await?;
                let updated = map_blast_row(&updated_row)?;
                tx.commit().await?;
                Ok(updated)
            }
            Some(BlastStatus::Paused) => {
                tx.rollback().await?;
                Ok(current)
            }
            _ => {
                tx.rollback().await?;
                Err(AppError::InvalidRequest(format!(
                    "cannot pause blast in '{}' status",
                    current.status
                )))
            }
        }
    }

    pub async fn resume(
        pool: &SqlitePool,
        device_id: &str,
        blast_id: &str,
    ) -> Result<BlastRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(blast_id)
            .fetch_optional(&mut *tx)
            .await?;
        let current = match row {
            Some(r) => map_blast_row(&r)?,
            None => return Err(AppError::NotFound(format!("blast '{blast_id}' not found"))),
        };
        match BlastStatus::parse(&current.status) {
            Some(BlastStatus::Paused) => {
                let next_status = if current.pending > 0 {
                    "queued"
                } else {
                    "completed"
                };
                sqlx::query(
                    "UPDATE blasts SET status = ?, updated_at = ? WHERE id = ? AND device_id = ?",
                )
                .bind(next_status)
                .bind(&now)
                .bind(blast_id)
                .bind(device_id)
                .execute(&mut *tx)
                .await?;
                let updated_row =
                    sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
                        .bind(device_id)
                        .bind(blast_id)
                        .fetch_one(&mut *tx)
                        .await?;
                let updated = map_blast_row(&updated_row)?;
                tx.commit().await?;
                Ok(updated)
            }
            Some(BlastStatus::Queued | BlastStatus::Running) => {
                tx.rollback().await?;
                Ok(current)
            }
            _ => {
                tx.rollback().await?;
                Err(AppError::InvalidRequest(format!(
                    "cannot resume blast in '{}' status",
                    current.status
                )))
            }
        }
    }

    pub async fn cancel(
        pool: &SqlitePool,
        device_id: &str,
        blast_id: &str,
    ) -> Result<BlastRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(blast_id)
            .fetch_optional(&mut *tx)
            .await?;
        let current = match row {
            Some(r) => map_blast_row(&r)?,
            None => return Err(AppError::NotFound(format!("blast '{blast_id}' not found"))),
        };
        if matches!(
            BlastStatus::parse(&current.status),
            Some(BlastStatus::Completed | BlastStatus::Cancelled | BlastStatus::Failed)
        ) {
            tx.rollback().await?;
            return Ok(current);
        }

        let cancelled_res = sqlx::query(
            r#"
            UPDATE blast_recipients
            SET status = 'cancelled'
            WHERE blast_id = ? AND status = 'pending'
            "#,
        )
        .bind(blast_id)
        .execute(&mut *tx)
        .await?;

        let newly_cancelled = cancelled_res.rows_affected() as i64;

        sqlx::query(
            r#"
            UPDATE blasts
            SET status = 'cancelled',
                pending = 0,
                cancelled = cancelled + ?,
                updated_at = ?
            WHERE id = ? AND device_id = ?
            "#,
        )
        .bind(newly_cancelled)
        .bind(&now)
        .bind(blast_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;

        let updated_row = sqlx::query("SELECT * FROM blasts WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(blast_id)
            .fetch_one(&mut *tx)
            .await?;
        let updated = map_blast_row(&updated_row)?;
        tx.commit().await?;
        Ok(updated)
    }

    /// Cancel all queued/running/paused blasts (and clear any active `sending` lock) for a device
    /// during ordered logout/delete teardown.
    pub async fn cancel_for_device(pool: &SqlitePool, device_id: &str) -> Result<u64, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;

        let rows = sqlx::query(
            "SELECT id FROM blasts WHERE device_id = ? AND (status IN ('queued', 'running', 'paused') OR sending > 0)",
        )
        .bind(device_id)
        .fetch_all(&mut *tx)
        .await?;

        let mut count = 0u64;
        for row in rows {
            let blast_id: String = row.try_get("id")?;
            let cancelled_res = sqlx::query(
                "UPDATE blast_recipients SET status = 'cancelled' WHERE blast_id = ? AND status = 'pending'",
            )
            .bind(&blast_id)
            .execute(&mut *tx)
            .await?;

            let sending_res = sqlx::query(
                r#"
                UPDATE blast_recipients
                SET status = 'unknown',
                    last_error = CASE WHEN last_error = '' THEN 'cancelled during device teardown' ELSE last_error END
                WHERE blast_id = ? AND status = 'sending'
                "#,
            )
            .bind(&blast_id)
            .execute(&mut *tx)
            .await?;

            let newly_cancelled = cancelled_res.rows_affected() as i64;
            let newly_unknown = sending_res.rows_affected() as i64;
            sqlx::query(
                r#"
                UPDATE blasts
                SET status = 'cancelled',
                    pending = 0,
                    sending = 0,
                    cancelled = cancelled + ?,
                    unknown = unknown + ?,
                    updated_at = ?
                WHERE id = ?
                "#,
            )
            .bind(newly_cancelled)
            .bind(newly_unknown)
            .bind(&now)
            .bind(&blast_id)
            .execute(&mut *tx)
            .await?;
            count += 1;
        }

        tx.commit().await?;
        Ok(count)
    }

    /// Startup recovery: transition any interrupted `sending` recipient rows to `unknown`
    /// and reconcile blast counters/status so duplicate sends never occur across restarts.
    pub async fn recover_interrupted_on_startup(pool: &SqlitePool) -> Result<u64, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;

        let stuck_res = sqlx::query(
            r#"
            UPDATE blast_recipients
            SET status = 'unknown',
                last_error = CASE WHEN last_error = '' THEN 'interrupted by server restart' ELSE last_error END
            WHERE status = 'sending'
            "#,
        )
        .execute(&mut *tx)
        .await?;

        let blast_rows = sqlx::query("SELECT * FROM blasts WHERE sending > 0")
            .fetch_all(&mut *tx)
            .await?;

        for row in blast_rows {
            let b = map_blast_row(&row)?;
            let next_status = if matches!(b.status.as_str(), "paused" | "cancelled") {
                b.status.as_str()
            } else if b.pending == 0 {
                "completed"
            } else {
                "running"
            };
            sqlx::query(
                r#"
                UPDATE blasts
                SET unknown = unknown + sending,
                    sending = 0,
                    status = ?,
                    updated_at = ?
                WHERE id = ?
                "#,
            )
            .bind(next_status)
            .bind(&now)
            .bind(&b.id)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(stuck_res.rows_affected())
    }

    pub async fn stats(pool: &SqlitePool) -> Result<BlastStats, AppError> {
        let row = sqlx::query(
            r#"
            SELECT
                COALESCE(SUM(CASE WHEN status = 'running' THEN 1 ELSE 0 END), 0) AS active,
                COALESCE(SUM(CASE WHEN status = 'queued' THEN 1 ELSE 0 END), 0) AS queued
            FROM blasts
            "#,
        )
        .fetch_one(pool)
        .await?;

        Ok(BlastStats {
            active: row.try_get("active")?,
            queued: row.try_get("queued")?,
        })
    }
}
