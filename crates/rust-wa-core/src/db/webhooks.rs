use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::domain::{
    CreateWebhookDeliveryInput, Paginated, PaginationQuery, WebhookDeliveryFilter,
    WebhookDeliveryRecord,
};
use crate::error::AppError;

pub const MAX_WEBHOOK_RESPONSE_BODY_BYTES: usize = 8 * 1024; // 8 KiB

pub struct WebhookRepo;

#[derive(Debug, Clone, Copy, Default)]
pub struct WebhookStats {
    pub pending: i64,
    pub delivered: i64,
    pub failed: i64,
}

/// Truncate a string to at most `max_bytes` on a valid UTF-8 character boundary.
pub fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn map_webhook_row(row: &sqlx::sqlite::SqliteRow) -> Result<WebhookDeliveryRecord, sqlx::Error> {
    Ok(WebhookDeliveryRecord {
        id: row.try_get("id")?,
        device_id: row.try_get("device_id")?,
        event_type: row.try_get("event_type")?,
        target_url: row.try_get("target_url")?,
        payload_json: row.try_get("payload_json")?,
        status: row.try_get("status")?,
        attempts: row.try_get("attempts")?,
        max_attempts: row.try_get("max_attempts")?,
        http_status: row.try_get("http_status")?,
        response_body: row.try_get("response_body")?,
        last_error: row.try_get("last_error")?,
        next_attempt_at: row.try_get("next_attempt_at")?,
        delivered_at: row.try_get("delivered_at")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl WebhookRepo {
    pub async fn enqueue(
        pool: &SqlitePool,
        input: CreateWebhookDeliveryInput,
    ) -> Result<WebhookDeliveryRecord, AppError> {
        let now = now_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO webhook_deliveries (
                id, device_id, event_type, target_url, payload_json,
                status, attempts, max_attempts, http_status, response_body,
                last_error, next_attempt_at, delivered_at, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, 'pending', 0, ?, NULL, '', '', ?, NULL, ?, ?)
            "#,
        )
        .bind(&input.id)
        .bind(&input.device_id)
        .bind(&input.event_type)
        .bind(&input.target_url)
        .bind(&input.payload_json)
        .bind(input.max_attempts.max(1))
        .bind(&input.next_attempt_at)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;

        Self::get(pool, &input.id).await
    }

    pub async fn get(pool: &SqlitePool, id: &str) -> Result<WebhookDeliveryRecord, AppError> {
        let row = sqlx::query("SELECT * FROM webhook_deliveries WHERE id = ?")
            .bind(id)
            .fetch_optional(pool)
            .await?;
        match row {
            Some(r) => Ok(map_webhook_row(&r)?),
            None => Err(AppError::NotFound(format!(
                "webhook delivery '{id}' not found"
            ))),
        }
    }

    pub async fn list(
        pool: &SqlitePool,
        filter: &WebhookDeliveryFilter,
    ) -> Result<Paginated<WebhookDeliveryRecord>, AppError> {
        let (limit, offset) = PaginationQuery {
            limit: filter.limit,
            offset: filter.offset,
        }
        .normalized(20, 200);

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) AS cnt FROM webhook_deliveries WHERE 1=1");
        apply_webhook_filters(&mut count_qb, filter);
        let total = count_qb
            .build()
            .fetch_one(pool)
            .await?
            .try_get::<i64, _>("cnt")?;

        let mut qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT * FROM webhook_deliveries WHERE 1=1");
        apply_webhook_filters(&mut qb, filter);
        qb.push(" ORDER BY created_at DESC, id DESC LIMIT ");
        qb.push_bind(limit);
        qb.push(" OFFSET ");
        qb.push_bind(offset);

        let rows = qb.build().fetch_all(pool).await?;
        let data = rows
            .iter()
            .map(map_webhook_row)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Paginated::new(data, limit, offset, total))
    }

    pub async fn list_due(
        pool: &SqlitePool,
        now: &str,
        limit: i64,
    ) -> Result<Vec<WebhookDeliveryRecord>, AppError> {
        let rows = sqlx::query(
            r#"
            SELECT * FROM webhook_deliveries
            WHERE status = 'pending' AND next_attempt_at <= ?
            ORDER BY next_attempt_at ASC, created_at ASC
            LIMIT ?
            "#,
        )
        .bind(now)
        .bind(limit.clamp(1, 200))
        .fetch_all(pool)
        .await?;

        rows.iter()
            .map(map_webhook_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(AppError::from)
    }

    pub async fn mark_delivered(
        pool: &SqlitePool,
        id: &str,
        attempts: i64,
        http_status: i64,
        response_body: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let truncated = truncate_utf8_bytes(response_body, MAX_WEBHOOK_RESPONSE_BODY_BYTES);
        sqlx::query(
            r#"
            UPDATE webhook_deliveries
            SET status = 'delivered',
                attempts = ?,
                http_status = ?,
                response_body = ?,
                last_error = '',
                delivered_at = ?,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(attempts)
        .bind(http_status)
        .bind(&truncated)
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn schedule_retry(
        pool: &SqlitePool,
        id: &str,
        attempts: i64,
        http_status: Option<i64>,
        response_body: &str,
        last_error: &str,
        next_attempt_at: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let truncated = truncate_utf8_bytes(response_body, MAX_WEBHOOK_RESPONSE_BODY_BYTES);
        sqlx::query(
            r#"
            UPDATE webhook_deliveries
            SET status = 'pending',
                attempts = ?,
                http_status = ?,
                response_body = ?,
                last_error = ?,
                next_attempt_at = ?,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(attempts)
        .bind(http_status)
        .bind(&truncated)
        .bind(last_error)
        .bind(next_attempt_at)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn mark_failed(
        pool: &SqlitePool,
        id: &str,
        attempts: i64,
        http_status: Option<i64>,
        response_body: &str,
        last_error: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let truncated = truncate_utf8_bytes(response_body, MAX_WEBHOOK_RESPONSE_BODY_BYTES);
        sqlx::query(
            r#"
            UPDATE webhook_deliveries
            SET status = 'failed',
                attempts = ?,
                http_status = ?,
                response_body = ?,
                last_error = ?,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(attempts)
        .bind(http_status)
        .bind(&truncated)
        .bind(last_error)
        .bind(&now)
        .bind(id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn replay(pool: &SqlitePool, id: &str) -> Result<WebhookDeliveryRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let res = sqlx::query(
            r#"
            UPDATE webhook_deliveries
            SET status = 'pending',
                attempts = 0,
                last_error = '',
                next_attempt_at = ?,
                delivered_at = NULL,
                updated_at = ?
            WHERE id = ?
            "#,
        )
        .bind(&now)
        .bind(&now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() == 0 {
            tx.rollback().await?;
            return Err(AppError::NotFound(format!(
                "webhook delivery '{id}' not found"
            )));
        }
        let row = sqlx::query("SELECT * FROM webhook_deliveries WHERE id = ?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        let updated = map_webhook_row(&row)?;
        tx.commit().await?;
        Ok(updated)
    }

    pub async fn stats(pool: &SqlitePool) -> Result<WebhookStats, AppError> {
        let row = sqlx::query(
            r#"
            SELECT
                COALESCE(SUM(CASE WHEN status = 'pending' THEN 1 ELSE 0 END), 0) AS pending,
                COALESCE(SUM(CASE WHEN status = 'delivered' THEN 1 ELSE 0 END), 0) AS delivered,
                COALESCE(SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END), 0) AS failed
            FROM webhook_deliveries
            "#,
        )
        .fetch_one(pool)
        .await?;

        Ok(WebhookStats {
            pending: row.try_get("pending")?,
            delivered: row.try_get("delivered")?,
            failed: row.try_get("failed")?,
        })
    }
}

fn apply_webhook_filters(qb: &mut QueryBuilder<Sqlite>, filter: &WebhookDeliveryFilter) {
    if let Some(dev) = filter
        .device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND device_id = ");
        qb.push_bind(dev.to_string());
    }
    if let Some(st) = filter
        .status
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND status = ");
        qb.push_bind(st.to_string());
    }
}
