use sqlx::{Row, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::domain::DeviceRecord;
use crate::error::AppError;

pub struct DeviceRepo;

#[derive(Debug, Clone)]
pub struct CreateDeviceParams {
    pub device_id: String,
    pub display_name: String,
    pub webhook_url: Option<String>,
    pub webhook_secret: String,
    pub webhook_events: String,
    pub webhook_headers: String,
    pub webhook_insecure_skip_verify: bool,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateDeviceWebhookParams {
    pub webhook_url: Option<Option<String>>,
    pub webhook_secret: Option<String>,
    pub webhook_events: Option<String>,
    pub webhook_headers: Option<String>,
    pub webhook_insecure_skip_verify: Option<bool>,
}

fn map_device_row(row: &sqlx::sqlite::SqliteRow) -> Result<DeviceRecord, sqlx::Error> {
    Ok(DeviceRecord {
        device_id: row.try_get("device_id")?,
        display_name: row.try_get("display_name")?,
        jid: row.try_get("jid")?,
        ad_jid: row.try_get("ad_jid")?,
        push_name: row.try_get("push_name")?,
        webhook_url: row.try_get("webhook_url")?,
        webhook_secret: row.try_get("webhook_secret")?,
        webhook_events: row.try_get("webhook_events")?,
        webhook_headers: row.try_get("webhook_headers")?,
        webhook_insecure_skip_verify: row.try_get::<i64, _>("webhook_insecure_skip_verify")? != 0,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl DeviceRepo {
    pub async fn create(
        pool: &SqlitePool,
        params: CreateDeviceParams,
    ) -> Result<DeviceRecord, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        let res = sqlx::query(
            r#"
            INSERT INTO devices (
                device_id, display_name, jid, ad_jid, push_name,
                webhook_url, webhook_secret, webhook_events, webhook_headers,
                webhook_insecure_skip_verify, created_at, updated_at
            ) VALUES (?, ?, '', '', '', ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(device_id) DO NOTHING
            "#,
        )
        .bind(&params.device_id)
        .bind(&params.display_name)
        .bind(&params.webhook_url)
        .bind(&params.webhook_secret)
        .bind(&params.webhook_events)
        .bind(&params.webhook_headers)
        .bind(i64::from(params.webhook_insecure_skip_verify))
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        if res.rows_affected() == 0 {
            tx.rollback().await?;
            return Err(AppError::InvalidRequest(format!(
                "device '{}' already exists",
                params.device_id
            )));
        }

        let row = sqlx::query(
            r#"
            SELECT device_id, display_name, jid, ad_jid, push_name,
                   webhook_url, webhook_secret, webhook_events, webhook_headers,
                   webhook_insecure_skip_verify, created_at, updated_at
            FROM devices
            WHERE device_id = ?
            "#,
        )
        .bind(&params.device_id)
        .fetch_one(&mut *tx)
        .await?;
        let created = map_device_row(&row)?;
        tx.commit().await?;
        Ok(created)
    }

    pub async fn get_optional(
        pool: &SqlitePool,
        device_id: &str,
    ) -> Result<Option<DeviceRecord>, AppError> {
        let row = sqlx::query(
            r#"
            SELECT device_id, display_name, jid, ad_jid, push_name,
                   webhook_url, webhook_secret, webhook_events, webhook_headers,
                   webhook_insecure_skip_verify, created_at, updated_at
            FROM devices
            WHERE device_id = ?
            "#,
        )
        .bind(device_id)
        .fetch_optional(pool)
        .await?;

        match row {
            Some(r) => Ok(Some(map_device_row(&r)?)),
            None => Ok(None),
        }
    }

    pub async fn get(pool: &SqlitePool, device_id: &str) -> Result<DeviceRecord, AppError> {
        Self::get_optional(pool, device_id)
            .await?
            .ok_or_else(|| AppError::DeviceNotFound(device_id.to_string()))
    }

    pub async fn list(pool: &SqlitePool) -> Result<Vec<DeviceRecord>, AppError> {
        let rows = sqlx::query(
            r#"
            SELECT device_id, display_name, jid, ad_jid, push_name,
                   webhook_url, webhook_secret, webhook_events, webhook_headers,
                   webhook_insecure_skip_verify, created_at, updated_at
            FROM devices
            ORDER BY created_at ASC, device_id ASC
            "#,
        )
        .fetch_all(pool)
        .await?;

        rows.iter()
            .map(map_device_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(AppError::from)
    }

    pub async fn count(pool: &SqlitePool) -> Result<i64, AppError> {
        let row = sqlx::query("SELECT COUNT(*) AS cnt FROM devices")
            .fetch_one(pool)
            .await?;
        Ok(row.try_get::<i64, _>("cnt")?)
    }

    pub async fn update_identity(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
        ad_jid: &str,
        push_name: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let res = sqlx::query(
            r#"
            UPDATE devices
            SET jid = ?, ad_jid = ?, push_name = ?, updated_at = ?
            WHERE device_id = ?
            "#,
        )
        .bind(jid)
        .bind(ad_jid)
        .bind(push_name)
        .bind(&now)
        .bind(device_id)
        .execute(pool)
        .await?;

        if res.rows_affected() == 0 {
            return Err(AppError::DeviceNotFound(device_id.to_string()));
        }
        Ok(())
    }

    pub async fn clear_identity(pool: &SqlitePool, device_id: &str) -> Result<(), AppError> {
        Self::update_identity(pool, device_id, "", "", "").await
    }

    pub async fn update_webhook(
        pool: &SqlitePool,
        device_id: &str,
        patch: UpdateDeviceWebhookParams,
    ) -> Result<DeviceRecord, AppError> {
        let mut tx = begin_immediate(pool).await?;
        let row = sqlx::query(
            r#"
            SELECT device_id, display_name, jid, ad_jid, push_name,
                   webhook_url, webhook_secret, webhook_events, webhook_headers,
                   webhook_insecure_skip_verify, created_at, updated_at
            FROM devices
            WHERE device_id = ?
            "#,
        )
        .bind(device_id)
        .fetch_optional(&mut *tx)
        .await?;

        let mut current = match row {
            Some(r) => map_device_row(&r)?,
            None => return Err(AppError::DeviceNotFound(device_id.to_string())),
        };
        if let Some(url_opt) = patch.webhook_url {
            current.webhook_url = url_opt;
        }
        if let Some(secret) = patch.webhook_secret {
            current.webhook_secret = secret;
        }
        if let Some(events) = patch.webhook_events {
            current.webhook_events = events;
        }
        if let Some(headers) = patch.webhook_headers {
            current.webhook_headers = headers;
        }
        if let Some(skip) = patch.webhook_insecure_skip_verify {
            current.webhook_insecure_skip_verify = skip;
        }
        let now = now_rfc3339();
        sqlx::query(
            r#"
            UPDATE devices
            SET webhook_url = ?, webhook_secret = ?, webhook_events = ?,
                webhook_headers = ?, webhook_insecure_skip_verify = ?, updated_at = ?
            WHERE device_id = ?
            "#,
        )
        .bind(&current.webhook_url)
        .bind(&current.webhook_secret)
        .bind(&current.webhook_events)
        .bind(&current.webhook_headers)
        .bind(i64::from(current.webhook_insecure_skip_verify))
        .bind(&now)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;

        current.updated_at = now;
        tx.commit().await?;
        Ok(current)
    }

    pub async fn clear_device_session_data(
        pool: &SqlitePool,
        device_id: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        for sql in [
            "DELETE FROM message_reactions WHERE device_id = ?",
            "DELETE FROM message_edits WHERE device_id = ?",
            "DELETE FROM messages WHERE device_id = ?",
            "DELETE FROM chats WHERE device_id = ?",
            "DELETE FROM contacts WHERE device_id = ?",
        ] {
            sqlx::query(sql).bind(device_id).execute(&mut *tx).await?;
        }
        sqlx::query(
            "UPDATE devices SET jid = '', ad_jid = '', push_name = '', updated_at = ? WHERE device_id = ?",
        )
        .bind(&now)
        .bind(device_id)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete(pool: &SqlitePool, device_id: &str) -> Result<bool, AppError> {
        let mut tx = begin_immediate(pool).await?;
        for sql in [
            "DELETE FROM message_reactions WHERE device_id = ?",
            "DELETE FROM message_edits WHERE device_id = ?",
            "DELETE FROM messages WHERE device_id = ?",
            "DELETE FROM chats WHERE device_id = ?",
            "DELETE FROM contacts WHERE device_id = ?",
            "DELETE FROM scheduled_sends WHERE device_id = ?",
            "DELETE FROM webhook_deliveries WHERE device_id = ?",
            "DELETE FROM blasts WHERE device_id = ?",
        ] {
            sqlx::query(sql).bind(device_id).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM idempotency_keys WHERE scope IN ('send:' || ?, 'blast:' || ?)")
            .bind(device_id)
            .bind(device_id)
            .execute(&mut *tx)
            .await?;
        let res = sqlx::query("DELETE FROM devices WHERE device_id = ?")
            .bind(device_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(res.rows_affected() > 0)
    }
}
