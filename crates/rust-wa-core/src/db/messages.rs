use std::collections::HashMap;

use sqlx::{QueryBuilder, Row, Sqlite, SqlitePool};

use crate::db::pool::{begin_immediate, now_rfc3339};
use crate::domain::{
    ChatMessagesFilter, MessageDetail, MessageEditRecord, MessageReactionRecord, MessageRecord,
    Paginated, PaginationQuery,
};
use crate::error::AppError;

pub struct MessageRepo;

#[derive(Debug, Clone)]
pub struct UpsertMessageParams {
    pub id: String,
    pub chat_jid: String,
    pub device_id: String,
    pub sender: String,
    pub sender_name: String,
    pub content: String,
    pub timestamp: String,
    pub is_from_me: bool,
    pub media_type: String,
    pub filename: String,
    pub mime_type: String,
    pub url: String,
    pub direct_path: String,
    pub media_key: Option<Vec<u8>>,
    pub file_sha256: Option<Vec<u8>>,
    pub file_enc_sha256: Option<Vec<u8>>,
    pub file_length: i64,
    pub context_metadata: String,
}

#[derive(Debug, Clone)]
pub struct UpsertReactionParams {
    pub device_id: String,
    pub chat_jid: String,
    pub message_id: String,
    pub reactor_jid: String,
    pub emoji: String,
    pub is_from_me: bool,
    pub reaction_timestamp: String,
}

#[derive(Debug, Clone)]
pub struct RecordEditParams {
    pub device_id: String,
    pub chat_jid: String,
    pub original_message_id: String,
    pub edit_event_id: String,
    pub editor: String,
    pub new_content: String,
    pub edited_at: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MessageStats {
    pub total: i64,
    pub sent: i64,
    pub received: i64,
}

fn map_message_row(row: &sqlx::sqlite::SqliteRow) -> Result<MessageRecord, sqlx::Error> {
    Ok(MessageRecord {
        id: row.try_get("id")?,
        chat_jid: row.try_get("chat_jid")?,
        device_id: row.try_get("device_id")?,
        sender: row.try_get("sender")?,
        sender_name: row.try_get("sender_name")?,
        content: row.try_get("content")?,
        timestamp: row.try_get("timestamp")?,
        is_from_me: row.try_get::<i64, _>("is_from_me")? != 0,
        is_starred: row.try_get::<i64, _>("is_starred")? != 0,
        is_pinned: row.try_get::<i64, _>("is_pinned")? != 0,
        is_revoked: row.try_get::<i64, _>("is_revoked")? != 0,
        media_type: row.try_get("media_type")?,
        filename: row.try_get("filename")?,
        mime_type: row.try_get("mime_type")?,
        url: row.try_get("url")?,
        direct_path: row.try_get("direct_path")?,
        media_key: row.try_get("media_key")?,
        file_sha256: row.try_get("file_sha256")?,
        file_enc_sha256: row.try_get("file_enc_sha256")?,
        file_length: row.try_get("file_length")?,
        context_metadata: row.try_get("context_metadata")?,
        created_at: row.try_get("created_at")?,
        updated_at: row.try_get("updated_at")?,
    })
}

impl MessageRepo {
    pub async fn upsert(pool: &SqlitePool, params: UpsertMessageParams) -> Result<(), AppError> {
        let _ = Self::upsert_returning_inserted(pool, params).await?;
        Ok(())
    }

    pub async fn upsert_returning_inserted(
        pool: &SqlitePool,
        params: UpsertMessageParams,
    ) -> Result<bool, AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;

        let existing = sqlx::query(
            "SELECT 1 FROM messages WHERE id = ? AND chat_jid = ? AND device_id = ? LIMIT 1",
        )
        .bind(&params.id)
        .bind(&params.chat_jid)
        .bind(&params.device_id)
        .fetch_optional(&mut *tx)
        .await?;
        let inserted = existing.is_none();

        sqlx::query(
            r#"
            INSERT INTO messages (
                id, chat_jid, device_id, sender, sender_name, content, timestamp,
                is_from_me, is_starred, is_pinned, is_revoked,
                media_type, filename, mime_type, url, direct_path,
                media_key, file_sha256, file_enc_sha256, file_length,
                context_metadata, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 0, 0, 0, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(id, chat_jid, device_id) DO UPDATE SET
                sender = CASE WHEN excluded.sender != '' THEN excluded.sender ELSE messages.sender END,
                sender_name = CASE WHEN excluded.sender_name != '' THEN excluded.sender_name ELSE messages.sender_name END,
                content = CASE WHEN excluded.content != '' THEN excluded.content ELSE messages.content END,
                media_type = CASE WHEN excluded.media_type != '' THEN excluded.media_type ELSE messages.media_type END,
                filename = CASE WHEN excluded.filename != '' THEN excluded.filename ELSE messages.filename END,
                mime_type = CASE WHEN excluded.mime_type != '' THEN excluded.mime_type ELSE messages.mime_type END,
                url = CASE WHEN excluded.url != '' THEN excluded.url ELSE messages.url END,
                direct_path = CASE WHEN excluded.direct_path != '' THEN excluded.direct_path ELSE messages.direct_path END,
                media_key = COALESCE(excluded.media_key, messages.media_key),
                file_sha256 = COALESCE(excluded.file_sha256, messages.file_sha256),
                file_enc_sha256 = COALESCE(excluded.file_enc_sha256, messages.file_enc_sha256),
                file_length = CASE WHEN excluded.file_length > 0 THEN excluded.file_length ELSE messages.file_length END,
                context_metadata = CASE WHEN excluded.context_metadata != '' THEN excluded.context_metadata ELSE messages.context_metadata END,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&params.id)
        .bind(&params.chat_jid)
        .bind(&params.device_id)
        .bind(&params.sender)
        .bind(&params.sender_name)
        .bind(&params.content)
        .bind(&params.timestamp)
        .bind(i64::from(params.is_from_me))
        .bind(&params.media_type)
        .bind(&params.filename)
        .bind(&params.mime_type)
        .bind(&params.url)
        .bind(&params.direct_path)
        .bind(&params.media_key)
        .bind(&params.file_sha256)
        .bind(&params.file_enc_sha256)
        .bind(params.file_length)
        .bind(&params.context_metadata)
        .bind(&now)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(inserted)
    }

    /// Fetch a message by ID with optional `chat_jid` disambiguation.
    /// Returns `INVALID_REQUEST` if `chat_jid` is `None` and multiple chats contain `message_id`.
    pub async fn get(
        pool: &SqlitePool,
        device_id: &str,
        message_id: &str,
        chat_jid: Option<&str>,
    ) -> Result<MessageRecord, AppError> {
        let rows = match chat_jid {
            Some(cj) => {
                sqlx::query(
                    r#"
                    SELECT * FROM messages
                    WHERE device_id = ? AND id = ? AND chat_jid = ?
                    "#,
                )
                .bind(device_id)
                .bind(message_id)
                .bind(cj)
                .fetch_all(pool)
                .await?
            }
            None => {
                sqlx::query(
                    r#"
                    SELECT * FROM messages
                    WHERE device_id = ? AND id = ?
                    "#,
                )
                .bind(device_id)
                .bind(message_id)
                .fetch_all(pool)
                .await?
            }
        };

        if rows.is_empty() {
            return Err(AppError::NotFound(format!(
                "message '{message_id}' not found"
            )));
        }
        if rows.len() > 1 {
            return Err(AppError::InvalidRequest(format!(
                "message '{message_id}' exists in multiple chats; pass chat_jid or phone to disambiguate"
            )));
        }
        Ok(map_message_row(&rows[0])?)
    }

    pub async fn list_for_chat(
        pool: &SqlitePool,
        device_id: &str,
        chat_jid: &str,
        filter: &ChatMessagesFilter,
    ) -> Result<Paginated<MessageDetail>, AppError> {
        let (limit, offset) = PaginationQuery {
            limit: filter.limit,
            offset: filter.offset,
        }
        .normalized(50, 200);

        let mut count_qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT COUNT(*) AS cnt FROM messages m WHERE m.device_id = ");
        count_qb.push_bind(device_id.to_string());
        count_qb.push(" AND m.chat_jid = ");
        count_qb.push_bind(chat_jid.to_string());
        apply_message_filters(&mut count_qb, filter);

        let count_row = count_qb.build().fetch_one(pool).await?;
        let total = count_row.try_get::<i64, _>("cnt")?;

        let mut qb: QueryBuilder<Sqlite> =
            QueryBuilder::new("SELECT m.* FROM messages m WHERE m.device_id = ");
        qb.push_bind(device_id.to_string());
        qb.push(" AND m.chat_jid = ");
        qb.push_bind(chat_jid.to_string());
        apply_message_filters(&mut qb, filter);
        qb.push(" ORDER BY m.timestamp DESC, m.id DESC LIMIT ");
        qb.push_bind(limit);
        qb.push(" OFFSET ");
        qb.push_bind(offset);

        let rows = qb.build().fetch_all(pool).await?;
        let records = rows
            .iter()
            .map(map_message_row)
            .collect::<Result<Vec<_>, _>>()?;

        if records.is_empty() {
            return Ok(Paginated::new(Vec::new(), limit, offset, total));
        }

        let mut reactions_map: HashMap<String, Vec<MessageReactionRecord>> = HashMap::new();
        let mut edits_map: HashMap<String, Vec<MessageEditRecord>> = HashMap::new();

        // Fetch bounded reactions and edits only for the paginated message IDs in this chat/device
        let mut react_qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT message_id, reactor_jid, emoji, is_from_me, reaction_timestamp \
             FROM message_reactions \
             WHERE device_id = ",
        );
        react_qb.push_bind(device_id);
        react_qb.push(" AND chat_jid = ");
        react_qb.push_bind(chat_jid);
        react_qb.push(" AND emoji != '' AND message_id IN (");
        {
            let mut separated = react_qb.separated(", ");
            for rec in &records {
                separated.push_bind(&rec.id);
            }
            separated.push_unseparated(") ORDER BY reaction_timestamp ASC");
        }

        let reaction_rows = react_qb.build().fetch_all(pool).await?;

        for rr in reaction_rows {
            let msg_id: String = rr.try_get("message_id")?;
            reactions_map
                .entry(msg_id)
                .or_default()
                .push(MessageReactionRecord {
                    reactor_jid: rr.try_get("reactor_jid")?,
                    emoji: rr.try_get("emoji")?,
                    is_from_me: rr.try_get::<i64, _>("is_from_me")? != 0,
                    timestamp: rr.try_get("reaction_timestamp")?,
                });
        }

        let mut edit_qb: QueryBuilder<Sqlite> = QueryBuilder::new(
            "SELECT original_message_id, edit_event_id, editor, new_content, edited_at, previous_content \
             FROM message_edits \
             WHERE device_id = ",
        );
        edit_qb.push_bind(device_id);
        edit_qb.push(" AND chat_jid = ");
        edit_qb.push_bind(chat_jid);
        edit_qb.push(" AND original_message_id IN (");
        {
            let mut separated = edit_qb.separated(", ");
            for rec in &records {
                separated.push_bind(&rec.id);
            }
            separated.push_unseparated(") ORDER BY edited_at ASC");
        }

        let edit_rows = edit_qb.build().fetch_all(pool).await?;

        for er in edit_rows {
            let msg_id: String = er.try_get("original_message_id")?;
            edits_map
                .entry(msg_id)
                .or_default()
                .push(MessageEditRecord {
                    edit_event_id: er.try_get("edit_event_id")?,
                    editor: er.try_get("editor")?,
                    previous_content: er.try_get("previous_content")?,
                    new_content: er.try_get("new_content")?,
                    edited_at: er.try_get("edited_at")?,
                });
        }

        let details = records
            .into_iter()
            .map(|r| {
                let context = if r.context_metadata.trim().is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::from_str(&r.context_metadata).unwrap_or(serde_json::Value::Null)
                };
                let reactions = reactions_map.remove(&r.id).unwrap_or_default();
                let edits = edits_map.remove(&r.id).unwrap_or_default();
                MessageDetail {
                    id: r.id,
                    chat_jid: r.chat_jid,
                    device_id: r.device_id,
                    sender: r.sender,
                    sender_name: r.sender_name,
                    content: r.content,
                    timestamp: r.timestamp,
                    is_from_me: r.is_from_me,
                    is_starred: r.is_starred,
                    is_pinned: r.is_pinned,
                    is_revoked: r.is_revoked,
                    media_type: r.media_type,
                    filename: r.filename,
                    mime_type: r.mime_type,
                    file_length: r.file_length,
                    context,
                    reactions,
                    edits,
                }
            })
            .collect();

        Ok(Paginated::new(details, limit, offset, total))
    }

    pub async fn mark_revoked(
        pool: &SqlitePool,
        device_id: &str,
        chat_jid: &str,
        message_id: &str,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        sqlx::query(
            r#"
            UPDATE messages
            SET is_revoked = 1, content = '', updated_at = ?
            WHERE device_id = ? AND chat_jid = ? AND id = ?
            "#,
        )
        .bind(&now)
        .bind(device_id)
        .bind(chat_jid)
        .bind(message_id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn delete_message(
        pool: &SqlitePool,
        device_id: &str,
        chat_jid: &str,
        message_id: &str,
    ) -> Result<(), AppError> {
        let mut tx = begin_immediate(pool).await?;
        sqlx::query(
            "DELETE FROM message_reactions WHERE device_id = ? AND chat_jid = ? AND message_id = ?",
        )
        .bind(device_id)
        .bind(chat_jid)
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "DELETE FROM message_edits WHERE device_id = ? AND chat_jid = ? AND original_message_id = ?",
        )
        .bind(device_id)
        .bind(chat_jid)
        .bind(message_id)
        .execute(&mut *tx)
        .await?;
        sqlx::query("DELETE FROM messages WHERE device_id = ? AND chat_jid = ? AND id = ?")
            .bind(device_id)
            .bind(chat_jid)
            .bind(message_id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn set_starred(
        pool: &SqlitePool,
        device_id: &str,
        chat_jid: &str,
        message_id: &str,
        starred: bool,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        sqlx::query(
            "UPDATE messages SET is_starred = ?, updated_at = ? WHERE device_id = ? AND chat_jid = ? AND id = ?",
        )
        .bind(i64::from(starred))
        .bind(&now)
        .bind(device_id)
        .bind(chat_jid)
        .bind(message_id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn set_pinned(
        pool: &SqlitePool,
        device_id: &str,
        chat_jid: &str,
        message_id: &str,
        pinned: bool,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        sqlx::query(
            "UPDATE messages SET is_pinned = ?, updated_at = ? WHERE device_id = ? AND chat_jid = ? AND id = ?",
        )
        .bind(i64::from(pinned))
        .bind(&now)
        .bind(device_id)
        .bind(chat_jid)
        .bind(message_id)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn upsert_reaction(
        pool: &SqlitePool,
        params: UpsertReactionParams,
    ) -> Result<(), AppError> {
        let now = now_rfc3339();
        sqlx::query(
            r#"
            INSERT INTO message_reactions (
                message_id, chat_jid, device_id, reactor_jid,
                emoji, is_from_me, reaction_timestamp, created_at, updated_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(message_id, chat_jid, reactor_jid, device_id) DO UPDATE SET
                emoji = excluded.emoji,
                is_from_me = excluded.is_from_me,
                reaction_timestamp = excluded.reaction_timestamp,
                updated_at = excluded.updated_at
            "#,
        )
        .bind(&params.message_id)
        .bind(&params.chat_jid)
        .bind(&params.device_id)
        .bind(&params.reactor_jid)
        .bind(&params.emoji)
        .bind(i64::from(params.is_from_me))
        .bind(&params.reaction_timestamp)
        .bind(&now)
        .bind(&now)
        .execute(pool)
        .await?;
        Ok(())
    }

    pub async fn record_edit(pool: &SqlitePool, params: RecordEditParams) -> Result<(), AppError> {
        let now = now_rfc3339();
        let mut tx = begin_immediate(pool).await?;

        let prev_row = sqlx::query(
            "SELECT content FROM messages WHERE device_id = ? AND chat_jid = ? AND id = ?",
        )
        .bind(&params.device_id)
        .bind(&params.chat_jid)
        .bind(&params.original_message_id)
        .fetch_optional(&mut *tx)
        .await?;

        let previous_content: String = prev_row
            .map(|r| r.try_get::<String, _>("content"))
            .transpose()?
            .unwrap_or_default();

        sqlx::query(
            r#"
            INSERT INTO message_edits (
                original_message_id, edit_event_id, chat_jid, device_id,
                editor, previous_content, new_content, edited_at, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            ON CONFLICT(original_message_id, chat_jid, edit_event_id, device_id) DO NOTHING
            "#,
        )
        .bind(&params.original_message_id)
        .bind(&params.edit_event_id)
        .bind(&params.chat_jid)
        .bind(&params.device_id)
        .bind(&params.editor)
        .bind(&previous_content)
        .bind(&params.new_content)
        .bind(&params.edited_at)
        .bind(&now)
        .execute(&mut *tx)
        .await?;

        sqlx::query(
            "UPDATE messages SET content = ?, updated_at = ? WHERE device_id = ? AND chat_jid = ? AND id = ?",
        )
        .bind(&params.new_content)
        .bind(&now)
        .bind(&params.device_id)
        .bind(&params.chat_jid)
        .bind(&params.original_message_id)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    pub async fn stats(pool: &SqlitePool) -> Result<MessageStats, AppError> {
        let row = sqlx::query(
            r#"
            SELECT
                COUNT(*) AS total,
                COALESCE(SUM(CASE WHEN is_from_me = 1 THEN 1 ELSE 0 END), 0) AS sent,
                COALESCE(SUM(CASE WHEN is_from_me = 0 THEN 1 ELSE 0 END), 0) AS received
            FROM messages
            "#,
        )
        .fetch_one(pool)
        .await?;

        Ok(MessageStats {
            total: row.try_get("total")?,
            sent: row.try_get("sent")?,
            received: row.try_get("received")?,
        })
    }
}

fn apply_message_filters(qb: &mut QueryBuilder<Sqlite>, filter: &ChatMessagesFilter) {
    if let Some(start) = filter
        .start_time
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND m.timestamp >= ");
        qb.push_bind(start.to_string());
    }
    if let Some(end) = filter
        .end_time
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        qb.push(" AND m.timestamp <= ");
        qb.push_bind(end.to_string());
    }
    if filter.media_only == Some(true) {
        qb.push(" AND m.media_type != ''");
    }
    if let Some(from_me) = filter.is_from_me {
        qb.push(" AND m.is_from_me = ");
        qb.push_bind(i64::from(from_me));
    }
    if let Some(search) = filter
        .search
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let pattern = format!("%{search}%");
        qb.push(" AND (m.content LIKE ");
        qb.push_bind(pattern.clone());
        qb.push(" OR m.filename LIKE ");
        qb.push_bind(pattern);
        qb.push(")");
    }
}
