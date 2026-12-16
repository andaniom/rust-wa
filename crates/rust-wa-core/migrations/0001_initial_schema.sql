-- Initial schema for rust-wa (11 tables)

CREATE TABLE IF NOT EXISTS devices (
    device_id TEXT PRIMARY KEY,
    display_name TEXT NOT NULL DEFAULT '',
    jid TEXT NOT NULL DEFAULT '',
    ad_jid TEXT NOT NULL DEFAULT '',
    push_name TEXT NOT NULL DEFAULT '',
    webhook_url TEXT,
    webhook_secret TEXT NOT NULL DEFAULT '',
    webhook_events TEXT NOT NULL DEFAULT '',
    webhook_headers TEXT NOT NULL DEFAULT '',
    webhook_insecure_skip_verify INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_devices_created_at
    ON devices(created_at);

CREATE TABLE IF NOT EXISTS chats (
    jid TEXT NOT NULL,
    device_id TEXT NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    last_message_time TEXT NOT NULL,
    ephemeral_expiration INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    pinned INTEGER NOT NULL DEFAULT 0,
    unread_count INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (jid, device_id)
);

CREATE INDEX IF NOT EXISTS idx_chats_device_activity
    ON chats(device_id, last_message_time DESC, jid, archived);

CREATE TABLE IF NOT EXISTS messages (
    id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    device_id TEXT NOT NULL,
    sender TEXT NOT NULL,
    sender_name TEXT NOT NULL DEFAULT '',
    content TEXT NOT NULL DEFAULT '',
    timestamp TEXT NOT NULL,
    is_from_me INTEGER NOT NULL DEFAULT 0,
    is_starred INTEGER NOT NULL DEFAULT 0,
    is_pinned INTEGER NOT NULL DEFAULT 0,
    is_revoked INTEGER NOT NULL DEFAULT 0,
    media_type TEXT NOT NULL DEFAULT '',
    filename TEXT NOT NULL DEFAULT '',
    mime_type TEXT NOT NULL DEFAULT '',
    url TEXT NOT NULL DEFAULT '',
    direct_path TEXT NOT NULL DEFAULT '',
    media_key BLOB,
    file_sha256 BLOB,
    file_enc_sha256 BLOB,
    file_length INTEGER NOT NULL DEFAULT 0,
    context_metadata TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (id, chat_jid, device_id)
);

CREATE INDEX IF NOT EXISTS idx_messages_device_chat_ts
    ON messages(device_id, chat_jid, timestamp DESC, id);

CREATE INDEX IF NOT EXISTS idx_messages_media_type
    ON messages(device_id, media_type);

CREATE TABLE IF NOT EXISTS message_reactions (
    message_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    device_id TEXT NOT NULL,
    reactor_jid TEXT NOT NULL,
    emoji TEXT NOT NULL DEFAULT '',
    is_from_me INTEGER NOT NULL DEFAULT 0,
    reaction_timestamp TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (message_id, reactor_jid, device_id)
);

CREATE TABLE IF NOT EXISTS message_edits (
    original_message_id TEXT NOT NULL,
    edit_event_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    device_id TEXT NOT NULL,
    editor TEXT NOT NULL DEFAULT '',
    previous_content TEXT NOT NULL DEFAULT '',
    new_content TEXT NOT NULL DEFAULT '',
    edited_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (original_message_id, edit_event_id, device_id)
);

CREATE TABLE IF NOT EXISTS scheduled_sends (
    id TEXT PRIMARY KEY,
    device_id TEXT NOT NULL,
    account TEXT NOT NULL,
    recipient TEXT NOT NULL,
    message_type TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    scheduled_at TEXT NOT NULL,
    timezone TEXT NOT NULL,
    recurrence TEXT NOT NULL DEFAULT 'once',
    weekdays_json TEXT NOT NULL DEFAULT '[]',
    day_of_month INTEGER,
    end_at TEXT,
    occurrence_limit INTEGER,
    occurrences_sent INTEGER NOT NULL DEFAULT 0,
    status TEXT NOT NULL DEFAULT 'pending',
    pending_message_id TEXT NOT NULL DEFAULT '',
    attempts INTEGER NOT NULL DEFAULT 0,
    last_error TEXT NOT NULL DEFAULT '',
    next_run_at TEXT NOT NULL,
    idempotency_key TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_scheduled_due
    ON scheduled_sends(status, next_run_at);

CREATE INDEX IF NOT EXISTS idx_scheduled_device
    ON scheduled_sends(device_id, created_at DESC);

CREATE TABLE IF NOT EXISTS blasts (
    id TEXT PRIMARY KEY,
    device_id TEXT NOT NULL,
    account TEXT NOT NULL,
    name TEXT NOT NULL,
    message_type TEXT NOT NULL,
    asset_json TEXT NOT NULL,
    request_hash TEXT NOT NULL,
    interval_seconds INTEGER NOT NULL CHECK(interval_seconds BETWEEN 2 AND 60),
    scheduled_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'queued',
    last_error TEXT NOT NULL DEFAULT '',
    pending INTEGER NOT NULL,
    sending INTEGER NOT NULL DEFAULT 0,
    sent INTEGER NOT NULL DEFAULT 0,
    failed INTEGER NOT NULL DEFAULT 0,
    unknown INTEGER NOT NULL DEFAULT 0,
    cancelled INTEGER NOT NULL DEFAULT 0,
    idempotency_key TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_blasts_due
    ON blasts(status, scheduled_at, created_at, id);

CREATE UNIQUE INDEX IF NOT EXISTS idx_blasts_sending
    ON blasts(account) WHERE sending = 1;

CREATE TABLE IF NOT EXISTS blast_recipients (
    blast_id TEXT NOT NULL REFERENCES blasts(id) ON DELETE CASCADE,
    row_num INTEGER NOT NULL,
    phone TEXT NOT NULL,
    resolved_jid TEXT,
    message TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    message_id TEXT NOT NULL DEFAULT '',
    last_error TEXT NOT NULL DEFAULT '',
    sent_at TEXT,
    PRIMARY KEY (blast_id, row_num)
);

CREATE INDEX IF NOT EXISTS idx_blast_recipients_status
    ON blast_recipients(blast_id, status, row_num);

CREATE UNIQUE INDEX IF NOT EXISTS idx_blast_recipients_resolved
    ON blast_recipients(blast_id, resolved_jid) WHERE resolved_jid IS NOT NULL;

CREATE TABLE IF NOT EXISTS blast_cooldowns (
    account TEXT PRIMARY KEY,
    next_at TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS webhook_deliveries (
    id TEXT PRIMARY KEY,
    device_id TEXT NOT NULL DEFAULT '',
    event_type TEXT NOT NULL,
    target_url TEXT NOT NULL,
    payload_json TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'pending',
    attempts INTEGER NOT NULL DEFAULT 0,
    max_attempts INTEGER NOT NULL DEFAULT 5,
    http_status INTEGER,
    response_body TEXT NOT NULL DEFAULT '',
    last_error TEXT NOT NULL DEFAULT '',
    next_attempt_at TEXT NOT NULL,
    delivered_at TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_due
    ON webhook_deliveries(status, next_attempt_at);

CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_device
    ON webhook_deliveries(device_id, created_at DESC);

CREATE TABLE IF NOT EXISTS idempotency_keys (
    scope TEXT NOT NULL,
    key TEXT NOT NULL,
    target_hash TEXT NOT NULL,
    response_json TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (scope, key)
);

CREATE INDEX IF NOT EXISTS idx_idempotency_expires_at
    ON idempotency_keys(expires_at);
