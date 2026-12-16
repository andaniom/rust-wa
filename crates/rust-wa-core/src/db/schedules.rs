use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::domain::{
    CreateScheduleInput, Paginated, PaginationQuery, ScheduleListFilter, ScheduledSendRecord,
};
use crate::error::AppError;

pub struct ScheduleRepo;

fn map_schedule_row(row: &sqlx::sqlite::SqliteRow) -> Result<ScheduledSendRecord, sqlx::Error> {
    Ok(ScheduledSendRecord {
        id: row.try_get("id")?,
        device_id: row.try_get("device_id")?,
        account: row.try_get("account")?,
        recipient: row.try_get("recipient")?,
        message_type: row.try_get("message_type")?,
        payload_json: row.try_get("payload_json")?,
        scheduled_at: row.try_get("scheduled_at")?,
        timezone: row.try_get("timezone")?,
        recurrence: row.try_get("recurrence")?,
        weekdays_json: row.try_get("weekdays_json")?,
        day_of_month: row.try_get("day_of_month")?,
        end_at: row.try_get("end_at")?,
        occurrence_limit: row.try_get("occurrence_limit")?,
        occurrences_sent: row.try_get("occurrences_sent")?,
        status: row.try_get("status")?,
        pending_message_id: row.try_get("pending_message_id")?,
        attempts: row.try_get("attempts")?,
        last_error: row.try_get("last_error")?,
        next_run_at: row.try_get("next_run_at")?,
        idempotency_key: row.try_get("idempotency_key")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl ScheduleRepo {
    pub async fn create(
        pool: &SqlitePool,
        input: CreateScheduleInput,
    ) -> Result<ScheduledSendRecord, AppError> {
        let now = now_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO scheduled_sends (
                id, device_id, account, recipient, message_type, payload_json,
                scheduled_at, timezone, recurrence, weekdays_json, day_of_month,
                end_at, occurrence_limit, occurrences_sent, status,
                pending_message_id, attempts, last_error, next_run_at,
                idempotency_key, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 0, 'pending', '', 0, '', ?, ?, ?, ?)
            "#,
        )
        .bind(&input.id)
        .bind(&input.device_id)
        .bind(&input.account)
        .bind(&input.recipient)
        .bind(&input.message_type)
        .bind(&input.payload_json)
        .bind(&input.scheduled_at)
        .bind(&input.timezone)
        .bind(input.recurrence.as_str())
        .bind(&input.weekdays_json)
        .bind(input.day_of_month)
        .bind(&input.end_at)
        .bind(input.occurrence_limit)
        .bind(&input.next_run_at)
        .bind(&input.idempotency_key)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get(pool, &input.device_id, &input.id).await
    }

    pub async fn get(
        pool: &SqlitePool,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        let row = sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(schedule_id)
            .fetch_optional(pool)
            .await?;

        match row {
            Some(r) => Ok(map_schedule_row(&r)?),
            None => Err(AppError::NotFound(format!(
                "schedule '{schedule_id}' not found"
            ))),
        }
    }

    pub async fn list(
        pool: &SqlitePool,
        device_id: &str,
        filter: &ScheduleListFilter,
    ) -> Result<Paginated<ScheduledSendRecord>, AppError> {
        let (limit, offset) = PaginationQuery {
            limit: filter.limit,
            offset: filter.offset,
        }
        .normalized(20, 200);

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) AS cnt FROM scheduled_sends WHERE device_id = ");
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
            QueryBuilder::new("SELECT * FROM scheduled_sends WHERE device_id = ");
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
            .map(map_schedule_row)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Paginated::new(data, limit, offset, total))
    }

    pub async fn claim_due_one(
        pool: &SqlitePool,
        now: &str,
        generated_message_id: &str,
    ) -> Result<Option<ScheduledSendRecord>, AppError> {
        let mut tx = begin_immediate(pool).await?;

        let row = sqlx::query(
            r#"
            SELECT s.*
            FROM scheduled_sends s
            LEFT JOIN blast_cooldowns c ON c.account = s.account
            WHERE s.status = 'pending'
              AND s.next_run_at <= ?
              AND NOT EXISTS (
                  SELECT 1 FROM scheduled_sends s2
                  WHERE s2.account = s.account AND s2.status = 'running'
              )
              AND NOT EXISTS (
                  SELECT 1 FROM blasts b2
                  WHERE b2.account = s.account AND b2.sending = 1
              )
              AND (c.next_at IS NULL OR c.next_at <= ?)
            ORDER BY s.next_run_at ASC, s.created_at ASC, s.id ASC
            LIMIT 1
            "#,
        )
        .bind(now)
        .bind(now)
        .fetch_optional(&mut *tx)
        .await?;

        let Some(r) = row else {
            tx.rollback().await?;
            return Ok(None);
        };

        let existing = map_schedule_row(&r)?;
        let pending_msg_id = if existing.pending_message_id.is_empty() {
            generated_message_id.to_string()
        } else {
            existing.pending_message_id.clone()
        };

        let claim_res = sqlx::query(
            r#"
            UPDATE scheduled_sends
            SET status = 'running',
                attempts = attempts + 1,
                pending_message_id = ?,
                updated_at = ?
            WHERE id = ? AND status = 'pending'
            "#,
        )
        .bind(&pending_msg_id)
        .bind(now)
        .bind(&existing.id)
        .execute(&mut *tx)
        .await?;

        if claim_res.rows_affected() != 1 {
            tx.rollback().await?;
            return Ok(None);
        }

        let updated_row = sqlx::query("SELECT * FROM scheduled_sends WHERE id = ?")
            .bind(&existing.id)
            .fetch_one(&mut *tx)
            .await?;
        let updated = map_schedule_row(&updated_row)?;
        tx.commit().await?;
        Ok(Some(updated))
    }

    pub async fn mark_occurrence_sent(
        pool: &SqlitePool,
        schedule_id: &str,
        next_run_at: Option<&str>,
        next_status: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        sqlx::query(
            r#"
            UPDATE scheduled_sends
            SET occurrences_sent = occurrences_sent + 1,
                attempts = 0,
                pending_message_id = '',
                last_error = '',
                next_run_at = COALESCE(?, next_run_at),
                status = CASE WHEN status IN ('paused', 'cancelled') THEN status ELSE ? END,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(next_run_at)
        .bind(next_status)
        .bind(&now)
        .bind(schedule_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn mark_attempt_failed(
        pool: &SqlitePool,
        schedule_id: &str,
        error: &str,
        next_run_at: Option<&str>,
        next_status: &str,
        reset_for_next_occurrence: bool,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        sqlx::query(
            r#"
            UPDATE scheduled_sends
            SET last_error = ?,
                next_run_at = COALESCE(?, next_run_at),
                attempts = CASE WHEN ? THEN 0 ELSE attempts END,
                pending_message_id = CASE WHEN ? THEN '' ELSE pending_message_id END,
                status = CASE WHEN status IN ('paused', 'cancelled') THEN status ELSE ? END,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(error)
        .bind(next_run_at)
        .bind(reset_for_next_occurrence)
        .bind(reset_for_next_occurrence)
        .bind(next_status)
        .bind(&now)
        .bind(schedule_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn pause(
        pool: &SqlitePool,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(schedule_id)
            .fetch_optional(&mut *tx)
            .await?;
        let current = match row {
            Some(r) => map_schedule_row(&r)?,
            None => {
                return Err(AppError::NotFound(format!(
                    "schedule '{schedule_id}' not found"
                )));
            }
        };
        if matches!(
            current.status.as_str(),
            "completed" | "cancelled" | "failed"
        ) {
            tx.rollback().await?;
            return Err(AppError::InvalidRequest(format!(
                "cannot pause schedule in '{}' status",
                current.status
            )));
        }
        sqlx::query(
            "UPDATE scheduled_sends SET status = 'paused', updated_at = ? WHERE id = ? AND device_id = ?",
        )
        .bind(&now)
        .bind(schedule_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
        let updated_row =
            sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
                .bind(device_id)
                .bind(schedule_id)
                .fetch_one(&mut *tx)
                .await?;
        let updated = map_schedule_row(&updated_row)?;
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn resume(
        pool: &SqlitePool,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(schedule_id)
            .fetch_optional(&mut *tx)
            .await?;
        let current = match row {
            Some(r) => map_schedule_row(&r)?,
            None => {
                return Err(AppError::NotFound(format!(
                    "schedule '{schedule_id}' not found"
                )));
            }
        };
        if current.status != "paused" && current.status != "pending" {
            tx.rollback().await?;
            return Err(AppError::InvalidRequest(format!(
                "cannot resume schedule in '{}' status",
                current.status
            )));
        }
        sqlx::query(
            "UPDATE scheduled_sends SET status = 'pending', updated_at = ? WHERE id = ? AND device_id = ?",
        )
        .bind(&now)
        .bind(schedule_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
        let updated_row =
            sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
                .bind(device_id)
                .bind(schedule_id)
                .fetch_one(&mut *tx)
                .await?;
        let updated = map_schedule_row(&updated_row)?;
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn cancel(
        pool: &SqlitePool,
        device_id: &str,
        schedule_id: &str,
    ) -> Result<ScheduledSendRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
            .bind(device_id)
            .bind(schedule_id)
            .fetch_optional(&mut *tx)
            .await?;
        let current = match row {
            Some(r) => map_schedule_row(&r)?,
            None => {
                return Err(AppError::NotFound(format!(
                    "schedule '{schedule_id}' not found"
                )));
            }
        };
        if matches!(current.status.as_str(), "completed" | "cancelled") {
            tx.rollback().await?;
            return Ok(current);
        }
        sqlx::query(
            "UPDATE scheduled_sends SET status = 'cancelled', updated_at = ? WHERE id = ? AND device_id = ?",
        )
        .bind(&now)
        .bind(schedule_id)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
        let updated_row =
            sqlx::query("SELECT * FROM scheduled_sends WHERE device_id = ? AND id = ?")
                .bind(device_id)
                .bind(schedule_id)
                .fetch_one(&mut *tx)
                .await?;
        let updated = map_schedule_row(&updated_row)?;
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn cancel_for_device(pool: &SqlitePool, device_id: &str) -> Result<u64, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let res = sqlx::query(
            r#"
            UPDATE scheduled_sends
            SET status = 'cancelled', updated_at = ?
            WHERE device_id = ? AND status IN ('pending', 'running', 'paused')
            "#,
        )
        .bind(&now)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(res.rows_affected())
    }

    /// Startup recovery: transition interrupted `running` schedules back to `pending` while
    /// preserving `attempts` and `pending_message_id` for idempotent retry.
    pub async fn recover_interrupted_on_startup(pool: &SqlitePool) -> Result<u64, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let res = sqlx::query(
            r#"
            UPDATE scheduled_sends
            SET status = 'pending',
                last_error = CASE WHEN last_error = '' THEN 'recovered after server restart' ELSE last_error END,
                updated_at = ?
            WHERE status = 'running'
            "#,
        )
        .bind(&now)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(res.rows_affected())
    }

    pub async fn record_account_cooldown(
        pool: &SqlitePool,
        account: &str,
        next_at: &str,
    ) -> Result<(), AppError> {
        sqlx::query(
            r#"
            INSERT INTO blast_cooldowns (account, next_at)
            VALUES (?, ?)
            ON CONFLICT(account) DO UPDATE SET
                next_at = CASE WHEN excluded.next_at > blast_cooldowns.next_at THEN excluded.next_at ELSE blast_cooldowns.next_at END
            "#,
        )
        .bind(account)
        .bind(next_at)
        .execute(pool)
        .await?;
        Ok(())
    }
}
