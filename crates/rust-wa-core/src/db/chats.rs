use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::db::pool::now_rfc3339;
use crate::domain::{ChatListFilter, ChatRecord, Paginated, PaginationQuery};
use crate::error::AppError;

pub struct ChatRepo;

#[derive(Debug, Clone)]
pub struct UpsertChatParams {
    pub jid: String,
    pub device_id: String,
    pub name: Option<String>,
    pub last_message_time: String,
    pub unread_delta: i64,
}

fn map_chat_row(row: &sqlx::sqlite::SqliteRow) -> Result<ChatRecord, sqlx::Error> {
    Ok(ChatRecord {
        jid: row.try_get("jid")?,
        device_id: row.try_get("device_id")?,
        name: row.try_get("name")?,
        last_message_time: row.try_get("last_message_time")?,
        ephemeral_expiration: row.try_get::<i64, _>("ephemeral_expiration")?.max(0) as u32,
        archived: row.try_get::<i64, _>("archived")? != 0,
        pinned: row.try_get::<i64, _>("pinned")? != 0,
        unread_count: row.try_get("unread_count")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl ChatRepo {
    pub async fn upsert(pool: &SqlitePool, params: UpsertChatParams) -> Result<(), AppError> {
        let now = now_rfc3339();
        let name = params.name.unwrap_or_default();
        sqlx::query(
            r#"
            INSERT INTO chats (
                jid, device_id, name, last_message_time,
                ephemeral_expiration, archived, pinned, unread_count,
                created_at, updated_at
            ) VALUES (?, ?, ?, ?, 0, 0, 0, ?, ?, ?)
            ON CONFLICT(jid, device_id) DO UPDATE SET
                name = CASE WHEN excluded.name != '' THEN excluded.name ELSE chats.name END,
                last_message_time = CASE
                    WHEN excluded.last_message_time > chats.last_message_time THEN excluded.last_message_time
                    ELSE chats.last_message_time
                END,
                unread_count = MAX(0, chats.unread_count + excluded.unread_count),
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&params.jid)
        .bind(&params.device_id)
        .bind(&name)
        .bind(&params.last_message_time)
        .bind(params.unread_delta.max(0))
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn get_optional(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
    ) -> Result<Option<ChatRecord>, AppError> {
        let row = sqlx::query(
            r#"
            SELECT jid, device_id, name, last_message_time,
                   ephemeral_expiration, archived, pinned, unread_count,
                   created_at, updated_at
            FROM chats
            WHERE device_id = ? AND jid = ?
            "#,
        )
        .bind(device_id)
        .bind(jid)
        .fetch_optional(pool)
        .await?;

        match row {
            Some(r) => Ok(Some(map_chat_row(&r)?)),
            None => Ok(None),
        }
    }

    pub async fn list(
        pool: &SqlitePool,
        device_id: &str,
        filter: &ChatListFilter,
    ) -> Result<Paginated<ChatRecord>, AppError> {
        let (limit, offset) = PaginationQuery {
            limit: filter.limit,
            offset: filter.offset,
        }
        .normalized(20, 200);

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) AS cnt FROM chats c WHERE c.device_id = ");
        count_qb.push_bind(device_id.to_string());
        apply_chat_filters(&mut count_qb, filter);

        let count_row = count_qb.build().fetch_one(pool).await?;
        let total = count_row.try_get::<i64, _>("cnt")?;

        let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT c.jid, c.device_id, c.name, c.last_message_time, \
             c.ephemeral_expiration, c.archived, c.pinned, c.unread_count, \
             c.created_at, c.updated_at \
             FROM chats c WHERE c.device_id = ",
        );
        qb.push_bind(device_id.to_string());
        apply_chat_filters(&mut qb, filter);
        qb.push(" ORDER BY c.pinned DESC, c.last_message_time DESC, c.jid ASC LIMIT ");
        qb.push_bind(limit);
        qb.push(" OFFSET ");
        qb.push_bind(offset);

        let rows = qb.build().fetch_all(pool).await?;
        let data = rows
            .iter()
            .map(map_chat_row)
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Paginated::new(data, limit, offset, total))
    }

    pub async fn set_pinned(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
        pinned: bool,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        Self::ensure_chat_exists(pool, device_id, jid, &now).await?;
        sqlx::query("UPDATE chats SET pinned = ?, updated_at = ? WHERE device_id = ? AND jid = ?")
            .bind(i64::from(pinned))
            .bind(&now)
            .bind(device_id)
            .bind(jid)
            .execute(pool)
            .await?;
        Ok(())
    }

    pub async fn set_archived(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
        archived: bool,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        Self::ensure_chat_exists(pool, device_id, jid, &now).await?;
        sqlx::query(
            "UPDATE chats SET archived = ?, updated_at = ? WHERE device_id = ? AND jid = ?",
        )
        .bind(i64::from(archived))
        .bind(&now)
        .bind(device_id)
        .bind(jid)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn set_ephemeral_expiration(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
        duration_secs: u32,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        Self::ensure_chat_exists(pool, device_id, jid, &now).await?;
        sqlx::query(
            "UPDATE chats SET ephemeral_expiration = ?, updated_at = ? WHERE device_id = ? AND jid = ?",
        )
        .bind(i64::from(duration_secs))
        .bind(&now)
        .bind(device_id)
        .bind(jid)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn set_unread_count(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
        unread_count: i64,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        Self::ensure_chat_exists(pool, device_id, jid, &now).await?;
        sqlx::query(
            "UPDATE chats SET unread_count = ?, updated_at = ? WHERE device_id = ? AND jid = ?",
        )
        .bind(unread_count.max(0))
        .bind(&now)
        .bind(device_id)
        .bind(jid)
        .execute(pool)
        .await?;
        Ok(())
    }

    async fn ensure_chat_exists(
        pool: &SqlitePool,
        device_id: &str,
        jid: &str,
        now: &str,
    ) -> Result<(), AppError> {
        sqlx::query(
            r#"
            INSERT INTO chats (
                jid, device_id, name, last_message_time,
                ephemeral_expiration, archived, pinned, unread_count,
                created_at, updated_at
            ) VALUES (?, ?, '', ?, 0, 0, 0, 0, ?, ?)
            ON CONFLICT(jid, device_id) DO NOTHING
            "#,
        )
        .bind(jid)
        .bind(device_id)
        .bind(now)
        .bind(now)
        .bind(now)
        .execute(pool)
        .await?;
        Ok(())
    }
}

fn apply_chat_filters(qb: &mut QueryBuilder<Sqlite>, filter: &ChatListFilter) {
    if let Some(archived) = filter.archived {
        qb.push(" AND c.archived = ");
        qb.push_bind(i64::from(archived));
    }
    if let Some(search) = filter
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{search}%");
        qb.push(" AND (c.name LIKE ");
        qb.push_bind(pattern.clone());
        qb.push(" OR c.jid LIKE ");
        qb.push_bind(pattern);
        qb.push(")");
    }
    if filter.has_media == Some(true) {
        qb.push(
            " AND EXISTS (SELECT 1 FROM messages m WHERE m.device_id = c.device_id AND m.chat_jid = c.jid AND m.media_type != '')",
        );
    } else if filter.has_media == Some(false) {
        qb.push(
            " AND NOT EXISTS (SELECT 1 FROM messages m WHERE m.device_id = c.device_id AND m.chat_jid = c.jid AND m.media_type != '')",
        );
    }
}
