use sqlx::{Row, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::domain::ContactEntry;
use crate::error::AppError;

pub struct ContactRepo;

fn non_empty_opt(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

fn map_contact_row(row: &sqlx::sqlite::SqliteRow) -> Result<ContactEntry, sqlx::Error> {
    Ok(ContactEntry {
        jid: row.try_get("jid")?,
        name: non_empty_opt(row.try_get("name")?),
        push_name: non_empty_opt(row.try_get("push_name")?),
        phone: non_empty_opt(row.try_get("phone")?),
    })
}

impl ContactRepo {
    pub async fn upsert(
        pool: &SqlitePool,
        device_id: &str,
        entry: &ContactEntry,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        let name = entry.name.as_deref().unwrap_or("");
        let push_name = entry.push_name.as_deref().unwrap_or("");
        let phone = entry.phone.as_deref().unwrap_or("");
        sqlx::query(
            r#"
            INSERT INTO contacts (device_id, jid, name, push_name, phone, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(device_id, jid) DO UPDATE SET
                name = CASE WHEN excluded.name != '' THEN excluded.name ELSE contacts.name END,
                push_name = CASE WHEN excluded.push_name != '' THEN excluded.push_name ELSE contacts.push_name END,
                phone = CASE WHEN excluded.phone != '' THEN excluded.phone ELSE contacts.phone END,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(device_id)
        .bind(&entry.jid)
        .bind(name)
        .bind(push_name)
        .bind(phone)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn upsert_many(
        pool: &SqlitePool,
        device_id: &str,
        entries: &[ContactEntry],
    ) -> Result<(), AppError> {
        if entries.is_empty() {
            return Ok(());
        }
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;
        for entry in entries {
            let name = entry.name.as_deref().unwrap_or("");
            let push_name = entry.push_name.as_deref().unwrap_or("");
            let phone = entry.phone.as_deref().unwrap_or("");
            sqlx::query(
                r#"
                INSERT INTO contacts (device_id, jid, name, push_name, phone, created_at, updated_at)
                VALUES (?, ?, ?, ?, ?, ?, ?)
                ON CONFLICT(device_id, jid) DO UPDATE SET
                    name = CASE WHEN excluded.name != '' THEN excluded.name ELSE contacts.name END,
                    push_name = CASE WHEN excluded.push_name != '' THEN excluded.push_name ELSE contacts.push_name END,
                    phone = CASE WHEN excluded.phone != '' THEN excluded.phone ELSE contacts.phone END,
                    updated_at = excluded.updated_at
                "#,
            )
            .bind(device_id)
            .bind(&entry.jid)
            .bind(name)
            .bind(push_name)
            .bind(phone)
            .bind(&now)
            .bind(&now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn delete(pool: &SqlitePool, device_id: &str, jid: &str) -> Result<bool, AppError> {
        let res = sqlx::query("DELETE FROM contacts WHERE device_id = ? AND jid = ?")
            .bind(device_id)
            .bind(jid)
            .execute(pool)
            .await?;
        Ok(res.rows_affected() > 0)
    }

    pub async fn list_for_device(
        pool: &SqlitePool,
        device_id: &str,
    ) -> Result<Vec<ContactEntry>, AppError> {
        let rows = sqlx::query(
            r#"
            SELECT jid, name, push_name, phone
            FROM contacts
            WHERE device_id = ?
            ORDER BY jid ASC
            "#,
        )
        .bind(device_id)
        .fetch_all(pool)
        .await?;

        rows.iter()
            .map(map_contact_row)
            .collect::<Result<Vec<_>, _>>()
            .map_err(AppError::from)
    }

    pub async fn delete_for_device(pool: &SqlitePool, device_id: &str) -> Result<u64, AppError> {
        let res = sqlx::query("DELETE FROM contacts WHERE device_id = ?")
            .bind(device_id)
            .execute(pool)
            .await?;
        Ok(res.rows_affected())
    }
}
