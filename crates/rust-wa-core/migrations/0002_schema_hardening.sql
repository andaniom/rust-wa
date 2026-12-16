-- Schema hardening: composite PKs with chat_jid for reactions/edits, covering indexes, and persistent contacts table.

CREATE TABLE message_reactions_new (
    message_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    device_id TEXT NOT NULL,
    reactor_jid TEXT NOT NULL,
    emoji TEXT NOT NULL DEFAULT '',
    is_from_me INTEGER NOT NULL DEFAULT 0,
    reaction_timestamp TEXT NOT NULL,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (message_id, chat_jid, reactor_jid, device_id)
);

INSERT OR IGNORE INTO message_reactions_new (
    message_id, chat_jid, device_id, reactor_jid,
    emoji, is_from_me, reaction_timestamp, created_at, updated_at
)
SELECT
    message_id, chat_jid, device_id, reactor_jid,
    emoji, is_from_me, reaction_timestamp, created_at, updated_at
FROM message_reactions;

DROP TABLE message_reactions;
ALTER TABLE message_reactions_new RENAME TO message_reactions;

CREATE INDEX IF NOT EXISTS idx_message_reactions_chat_msg
    ON message_reactions(device_id, chat_jid, message_id, reaction_timestamp);

CREATE TABLE message_edits_new (
    original_message_id TEXT NOT NULL,
    edit_event_id TEXT NOT NULL,
    chat_jid TEXT NOT NULL,
    device_id TEXT NOT NULL,
    editor TEXT NOT NULL DEFAULT '',
    previous_content TEXT NOT NULL DEFAULT '',
    new_content TEXT NOT NULL DEFAULT '',
    edited_at TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (original_message_id, chat_jid, edit_event_id, device_id)
);

INSERT OR IGNORE INTO message_edits_new (
    original_message_id, edit_event_id, chat_jid, device_id,
    editor, previous_content, new_content, edited_at, created_at
)
SELECT
    original_message_id, edit_event_id, chat_jid, device_id,
    editor, previous_content, new_content, edited_at, created_at
FROM message_edits;

DROP TABLE message_edits;
ALTER TABLE message_edits_new RENAME TO message_edits;

CREATE INDEX IF NOT EXISTS idx_message_edits_chat_msg
    ON message_edits(device_id, chat_jid, original_message_id, edited_at);

CREATE INDEX IF NOT EXISTS idx_chats_device_pinned_activity
    ON chats(device_id, pinned DESC, last_message_time DESC, jid);

CREATE INDEX IF NOT EXISTS idx_webhook_deliveries_status_created
    ON webhook_deliveries(status, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_scheduled_account
    ON scheduled_sends(account, status, next_run_at);

CREATE TABLE IF NOT EXISTS contacts (
    device_id TEXT NOT NULL,
    jid TEXT NOT NULL,
    name TEXT NOT NULL DEFAULT '',
    push_name TEXT NOT NULL DEFAULT '',
    phone TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (device_id, jid)
);

CREATE INDEX IF NOT EXISTS idx_contacts_device_jid
    ON contacts(device_id, jid);
