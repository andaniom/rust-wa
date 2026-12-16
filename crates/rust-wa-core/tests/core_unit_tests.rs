use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use chrono::{DateTime, Duration, TimeZone, Utc};
use sqlx::Row;

use rust_wa_core::Config;
use rust_wa_core::db::{
    BlastRepo, ChatRepo, ContactRepo, CreateDeviceParams, DeviceRepo, IdempotencyRepo,
    IdempotencyReserveResult, MAX_WEBHOOK_RESPONSE_BODY_BYTES, MessageRepo,
    RecipientFinishOutcome, RecordEditParams, ScheduleRepo, UpdateDeviceWebhookParams,
    UpsertChatParams, UpsertMessageParams, UpsertReactionParams, WebhookRepo,
    create_in_memory_pool, create_pool, format_rfc3339_utc, now_rfc3339, truncate_utf8_bytes,
};
use rust_wa_core::domain::{
    BlastListFilter, BlastMessageType, BlastRecipientInput, ChatListFilter, ChatMessagesFilter,
    ContactEntry, CreateBlastInput, CreateScheduleInput, CreateWebhookDeliveryInput,
    ScheduleListFilter, ScheduleRecurrence, WebhookDeliveryFilter, compute_sender_ref,
    normalize_jid, validate_device_id,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::{
    OutboundUrlErrorKind, is_forbidden_ip, validate_outbound_url,
    validate_outbound_url_classified, validate_webhook_headers,
};

#[tokio::test]
async fn test_migrations_and_file_pool_pragmas() {
    let dir = std::env::temp_dir().join(format!("rust-wa-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_file = dir.join("test.db");

    let pool = create_pool(db_file.to_str().unwrap()).await.unwrap();

    let journal: String = sqlx::query("PRAGMA journal_mode")
        .fetch_one(&pool)
        .await
        .unwrap()
        .try_get(0)
        .unwrap();
    assert_eq!(journal.to_ascii_lowercase(), "wal");

    let fk: i64 = sqlx::query("PRAGMA foreign_keys")
        .fetch_one(&pool)
        .await
        .unwrap()
        .try_get(0)
        .unwrap();
    assert_eq!(fk, 1);

    // Verify all 12 tables exist
    let rows = sqlx::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE '_sqlx%'",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let names: Vec<String> = rows.iter().map(|r| r.try_get("name").unwrap()).collect();
    for expected in [
        "devices",
        "chats",
        "messages",
        "message_reactions",
        "message_edits",
        "contacts",
        "scheduled_sends",
        "blasts",
        "blast_recipients",
        "blast_cooldowns",
        "webhook_deliveries",
        "idempotency_keys",
    ] {
        assert!(
            names.contains(&expected.to_string()),
            "missing table {expected}, found {names:?}"
        );
    }

    // Verify M1 covering indexes exist
    let idx_rows =
        sqlx::query("SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_%'")
            .fetch_all(&pool)
            .await
            .unwrap();
    let idx_names: Vec<String> = idx_rows.iter().map(|r| r.try_get("name").unwrap()).collect();
    for expected_idx in [
        "idx_message_reactions_chat_msg",
        "idx_message_edits_chat_msg",
        "idx_chats_device_pinned_activity",
        "idx_webhook_deliveries_status_created",
        "idx_scheduled_account",
        "idx_contacts_device_jid",
    ] {
        assert!(
            idx_names.contains(&expected_idx.to_string()),
            "missing index {expected_idx}, found {idx_names:?}"
        );
    }

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_devices_crud() {
    let pool = create_in_memory_pool().await.unwrap();

    let dev = DeviceRepo::create(
        &pool,
        CreateDeviceParams {
            device_id: "dev-1".to_string(),
            display_name: "Primary".to_string(),
            webhook_url: Some("https://example.com/hook".to_string()),
            webhook_secret: "sec".to_string(),
            webhook_events: "message,message.ack".to_string(),
            webhook_headers: r#"{"X-Tenant":"acme"}"#.to_string(),
            webhook_insecure_skip_verify: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(dev.device_id, "dev-1");
    assert_eq!(dev.display_name, "Primary");

    // Duplicate device fails
    let dup = DeviceRepo::create(
        &pool,
        CreateDeviceParams {
            device_id: "dev-1".to_string(),
            display_name: "Dup".to_string(),
            webhook_url: None,
            webhook_secret: String::new(),
            webhook_events: String::new(),
            webhook_headers: String::new(),
            webhook_insecure_skip_verify: false,
        },
    )
    .await;
    assert!(matches!(dup, Err(AppError::InvalidRequest(_))));

    DeviceRepo::update_identity(
        &pool,
        "dev-1",
        "628111@s.whatsapp.net",
        "628111:1@s.whatsapp.net",
        "Alice",
    )
    .await
    .unwrap();

    let updated = DeviceRepo::update_webhook(
        &pool,
        "dev-1",
        UpdateDeviceWebhookParams {
            webhook_url: Some(Some("https://example.com/hook2".to_string())),
            webhook_insecure_skip_verify: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(updated.jid, "628111@s.whatsapp.net");
    assert_eq!(updated.push_name, "Alice");
    assert_eq!(
        updated.webhook_url.as_deref(),
        Some("https://example.com/hook2")
    );
    assert!(updated.webhook_insecure_skip_verify);

    assert_eq!(DeviceRepo::count(&pool).await.unwrap(), 1);
    assert!(DeviceRepo::delete(&pool, "dev-1").await.unwrap());
    assert_eq!(DeviceRepo::count(&pool).await.unwrap(), 0);
}

#[tokio::test]
async fn test_chats_messages_pagination_reactions_edits_and_disambiguation() {
    let pool = create_in_memory_pool().await.unwrap();

    for i in 1..=5 {
        let chat_jid = format!("628000000{i}@s.whatsapp.net");
        ChatRepo::upsert(
            &pool,
            UpsertChatParams {
                jid: chat_jid.clone(),
                device_id: "dev-1".to_string(),
                name: Some(format!("User {i}")),
                last_message_time: format!("2026-12-15T12:0{i}:00Z"),
                unread_delta: 1,
            },
        )
        .await
        .unwrap();
    }

    let page1 = ChatRepo::list(
        &pool,
        "dev-1",
        &ChatListFilter {
            limit: Some(2),
            offset: Some(0),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page1.pagination.total, 5);
    assert_eq!(page1.data.len(), 2);
    assert_eq!(page1.data[0].name, "User 5");

    let chat1 = "6280000001@s.whatsapp.net";
    let chat2 = "6280000002@s.whatsapp.net";

    MessageRepo::upsert(
        &pool,
        UpsertMessageParams {
            id: "MSG-SHARED".to_string(),
            chat_jid: chat1.to_string(),
            device_id: "dev-1".to_string(),
            sender: chat1.to_string(),
            sender_name: "User 1".to_string(),
            content: "hello".to_string(),
            timestamp: "2026-12-15T12:10:00Z".to_string(),
            is_from_me: false,
            media_type: String::new(),
            filename: String::new(),
            mime_type: String::new(),
            url: String::new(),
            direct_path: String::new(),
            media_key: None,
            file_sha256: None,
            file_enc_sha256: None,
            file_length: 0,
            context_metadata: String::new(),
        },
    )
    .await
    .unwrap();

    MessageRepo::upsert(
        &pool,
        UpsertMessageParams {
            id: "MSG-SHARED".to_string(),
            chat_jid: chat2.to_string(),
            device_id: "dev-1".to_string(),
            sender: chat2.to_string(),
            sender_name: "User 2".to_string(),
            content: "photo".to_string(),
            timestamp: "2026-12-15T12:11:00Z".to_string(),
            is_from_me: true,
            media_type: "image".to_string(),
            filename: "pic.jpg".to_string(),
            mime_type: "image/jpeg".to_string(),
            url: String::new(),
            direct_path: String::new(),
            media_key: None,
            file_sha256: None,
            file_enc_sha256: None,
            file_length: 1024,
            context_metadata: String::new(),
        },
    )
    .await
    .unwrap();

    // Ambiguous lookup without chat_jid fails with InvalidRequest
    let amb = MessageRepo::get(&pool, "dev-1", "MSG-SHARED", None).await;
    assert!(matches!(amb, Err(AppError::InvalidRequest(_))));

    // Disambiguated lookup succeeds
    let msg2 = MessageRepo::get(&pool, "dev-1", "MSG-SHARED", Some(chat2))
        .await
        .unwrap();
    assert_eq!(msg2.media_type, "image");

    // Reaction + Edit
    MessageRepo::upsert_reaction(
        &pool,
        UpsertReactionParams {
            device_id: "dev-1".to_string(),
            chat_jid: chat1.to_string(),
            message_id: "MSG-SHARED".to_string(),
            reactor_jid: chat1.to_string(),
            emoji: "👍".to_string(),
            is_from_me: false,
            reaction_timestamp: "2026-12-15T12:12:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    MessageRepo::record_edit(
        &pool,
        RecordEditParams {
            device_id: "dev-1".to_string(),
            chat_jid: chat1.to_string(),
            original_message_id: "MSG-SHARED".to_string(),
            edit_event_id: "EDIT-1".to_string(),
            editor: chat1.to_string(),
            new_content: "hello edited".to_string(),
            edited_at: "2026-12-15T12:13:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    let msgs = MessageRepo::list_for_chat(&pool, "dev-1", chat1, &ChatMessagesFilter::default())
        .await
        .unwrap();
    assert_eq!(msgs.pagination.total, 1);
    assert_eq!(msgs.data[0].content, "hello edited");
    assert_eq!(msgs.data[0].reactions.len(), 1);
    assert_eq!(msgs.data[0].reactions[0].emoji, "👍");
    assert_eq!(msgs.data[0].edits.len(), 1);
    assert_eq!(msgs.data[0].edits[0].previous_content, "hello");
    assert_eq!(msgs.data[0].edits[0].new_content, "hello edited");

    // has_media chat filter
    let media_chats = ChatRepo::list(
        &pool,
        "dev-1",
        &ChatListFilter {
            has_media: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(media_chats.pagination.total, 1);
    assert_eq!(media_chats.data[0].jid, chat2);
}

#[tokio::test]
async fn test_blasts_atomic_claiming_single_flight_cooldown_and_recovery() {
    let pool = create_in_memory_pool().await.unwrap();

    let blast = BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-1".to_string(),
            device_id: "dev-1".to_string(),
            account: "628111@s.whatsapp.net".to_string(),
            name: "Promo".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "hash1".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![
                BlastRecipientInput {
                    row_num: 1,
                    phone: "62801".to_string(),
                    resolved_jid: "62801@s.whatsapp.net".to_string(),
                    message: "Hi 1".to_string(),
                },
                BlastRecipientInput {
                    row_num: 2,
                    phone: "62802".to_string(),
                    resolved_jid: "62802@s.whatsapp.net".to_string(),
                    message: "Hi 2".to_string(),
                },
                BlastRecipientInput {
                    row_num: 3,
                    phone: "62803".to_string(),
                    resolved_jid: "62803@s.whatsapp.net".to_string(),
                    message: "Hi 3".to_string(),
                },
            ],
        },
    )
    .await
    .unwrap();
    assert_eq!(blast.pending, 3);

    // Second blast sharing the SAME WhatsApp account
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-2".to_string(),
            device_id: "dev-2".to_string(),
            account: "628111@s.whatsapp.net".to_string(),
            name: "Second".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "hash2".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![BlastRecipientInput {
                row_num: 1,
                phone: "62804".to_string(),
                resolved_jid: "62804@s.whatsapp.net".to_string(),
                message: "Hi 4".to_string(),
            }],
        },
    )
    .await
    .unwrap();

    // Claim 1st recipient
    let c1 = BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:00Z")
        .await
        .unwrap()
        .expect("should claim row 1");
    assert_eq!(c1.blast.id, "blast-1");
    assert_eq!(c1.recipient.row_num, 1);
    assert_eq!(c1.blast.pending, 2);
    assert_eq!(c1.blast.sending, 1);

    // Single-flight lock blocks concurrent claim on the same account (even for blast-2)
    let blocked = BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:00Z")
        .await
        .unwrap();
    assert!(blocked.is_none());

    // Finish row 1 with cooldown until 00:01:05Z
    let after_finish = BlastRepo::finish_recipient(
        &pool,
        "blast-1",
        1,
        "628111@s.whatsapp.net",
        RecipientFinishOutcome::Sent {
            message_id: "WA-1".to_string(),
            sent_at: "2026-01-01T00:01:00Z".to_string(),
        },
        "2026-01-01T00:01:05Z",
    )
    .await
    .unwrap();
    assert_eq!(after_finish.sent, 1);
    assert_eq!(after_finish.sending, 0);
    assert_eq!(after_finish.pending, 2);

    // Cooldown prevents claim before 00:01:05Z
    assert!(
        BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:03Z")
            .await
            .unwrap()
            .is_none()
    );

    // Claim row 2 after cooldown
    let c2 = BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:06Z")
        .await
        .unwrap()
        .expect("should claim row 2");
    assert_eq!(c2.recipient.row_num, 2);

    // Simulate server crash while row 2 is `sending`: startup recovery marks it `unknown`
    let recovered = BlastRepo::recover_interrupted_on_startup(&pool)
        .await
        .unwrap();
    assert_eq!(recovered, 1);

    let b1_after_rec = BlastRepo::get(&pool, "dev-1", "blast-1").await.unwrap();
    assert_eq!(b1_after_rec.sending, 0);
    assert_eq!(b1_after_rec.unknown, 1);
    assert_eq!(b1_after_rec.pending, 1);

    // Cancel blast-1 -> row 3 moves from pending -> cancelled
    let cancelled = BlastRepo::cancel(&pool, "dev-1", "blast-1").await.unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.pending, 0);
    assert_eq!(cancelled.cancelled, 1);

    let rec_list =
        BlastRepo::list_recipients(&pool, "dev-1", "blast-1", &BlastListFilter::default())
            .await
            .unwrap();
    assert_eq!(rec_list.data[0].status, "sent");
    assert_eq!(rec_list.data[1].status, "unknown");
    assert_eq!(rec_list.data[2].status, "cancelled");
}

#[tokio::test]
async fn test_schedules_claim_recovery_and_lifecycle() {
    let pool = create_in_memory_pool().await.unwrap();

    let sched = ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sch-1".to_string(),
            device_id: "dev-1".to_string(),
            account: "628111@s.whatsapp.net".to_string(),
            recipient: "628222@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"hi"}"#.to_string(),
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Daily,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: Some(5),
            next_run_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(sched.status, "pending");

    let claimed = ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:01:00Z", "GEN-MSG-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.status, "running");
    assert_eq!(claimed.attempts, 1);
    assert_eq!(claimed.pending_message_id, "GEN-MSG-1");

    // Simulate crash during running -> recover back to pending preserving pending_message_id
    let rec_cnt = ScheduleRepo::recover_interrupted_on_startup(&pool)
        .await
        .unwrap();
    assert_eq!(rec_cnt, 1);

    let re_claimed = ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:02:00Z", "GEN-MSG-2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(re_claimed.pending_message_id, "GEN-MSG-1");
    assert_eq!(re_claimed.attempts, 2);

    ScheduleRepo::mark_occurrence_sent(&pool, "sch-1", Some("2026-01-02T00:00:00Z"), "pending")
        .await
        .unwrap();

    let paused = ScheduleRepo::pause(&pool, "dev-1", "sch-1").await.unwrap();
    assert_eq!(paused.status, "paused");
    assert_eq!(paused.occurrences_sent, 1);

    let resumed = ScheduleRepo::resume(&pool, "dev-1", "sch-1").await.unwrap();
    assert_eq!(resumed.status, "pending");

    let list = ScheduleRepo::list(&pool, "dev-1", &ScheduleListFilter::default())
        .await
        .unwrap();
    assert_eq!(list.pagination.total, 1);
}

#[tokio::test]
async fn test_webhooks_repo_and_utf8_8kib_truncation() {
    // Multi-byte crab emoji is 4 bytes; verify truncation never splits mid-codepoint
    let repeated = "🦀".repeat(3000); // 12,000 bytes
    let truncated = truncate_utf8_bytes(&repeated, MAX_WEBHOOK_RESPONSE_BODY_BYTES);
    assert!(truncated.len() <= MAX_WEBHOOK_RESPONSE_BODY_BYTES);
    assert_eq!(truncated.len(), 8192);

    let pool = create_in_memory_pool().await.unwrap();
    let rec = WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "wh-1".to_string(),
            device_id: "dev-1".to_string(),
            event_type: "message".to_string(),
            target_url: "https://example.com/wh".to_string(),
            payload_json: "{}".to_string(),
            max_attempts: 5,
            next_attempt_at: "2026-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();
    assert_eq!(rec.status, "pending");

    let due = WebhookRepo::list_due(&pool, "2026-01-01T00:01:00Z", 10)
        .await
        .unwrap();
    assert_eq!(due.len(), 1);

    WebhookRepo::schedule_retry(
        &pool,
        "wh-1",
        1,
        Some(502),
        &repeated,
        "bad gateway",
        "2026-01-01T00:02:00Z",
    )
    .await
    .unwrap();

    let retried = WebhookRepo::get(&pool, "wh-1").await.unwrap();
    assert_eq!(retried.attempts, 1);
    assert_eq!(retried.response_body.len(), MAX_WEBHOOK_RESPONSE_BODY_BYTES);

    WebhookRepo::mark_delivered(&pool, "wh-1", 2, 200, "ok")
        .await
        .unwrap();
    let delivered = WebhookRepo::list(&pool, &WebhookDeliveryFilter::default())
        .await
        .unwrap();
    assert_eq!(delivered.data[0].status, "delivered");

    let replayed = WebhookRepo::replay(&pool, "wh-1").await.unwrap();
    assert_eq!(replayed.status, "pending");
    assert_eq!(replayed.attempts, 0);
}

#[tokio::test]
async fn test_idempotency_atomic_reserve_replay_collision_and_prune() {
    let pool = create_in_memory_pool().await.unwrap();

    let r1 = IdempotencyRepo::check_and_reserve(&pool, "send:dev-1", "k1", "hash-a", 300)
        .await
        .unwrap();
    assert_eq!(r1, IdempotencyReserveResult::Acquired);

    // Concurrent check while response not yet stored -> InFlight
    let r2 = IdempotencyRepo::check_and_reserve(&pool, "send:dev-1", "k1", "hash-a", 300)
        .await
        .unwrap();
    assert_eq!(r2, IdempotencyReserveResult::InFlight);

    // Different payload hash -> IDEMPOTENCY_KEY_REUSED (409)
    let mismatch =
        IdempotencyRepo::check_and_reserve(&pool, "send:dev-1", "k1", "hash-b", 300).await;
    assert!(matches!(mismatch, Err(AppError::IdempotencyKeyReused)));

    // Store final response -> Replay
    IdempotencyRepo::store_response(&pool, "send:dev-1", "k1", r#"{"ok":true}"#)
        .await
        .unwrap();
    let r3 = IdempotencyRepo::check_and_reserve(&pool, "send:dev-1", "k1", "hash-a", 300)
        .await
        .unwrap();
    assert_eq!(
        r3,
        IdempotencyReserveResult::Replay(r#"{"ok":true}"#.to_string())
    );

    // Force expiry and prune
    let past =
        (Utc::now() - Duration::seconds(10)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    sqlx::query("UPDATE idempotency_keys SET expires_at = ? WHERE key = 'k1'")
        .bind(&past)
        .execute(&pool)
        .await
        .unwrap();

    let pruned = IdempotencyRepo::prune_expired(&pool).await.unwrap();
    assert_eq!(pruned, 1);

    let r4 = IdempotencyRepo::check_and_reserve(&pool, "send:dev-1", "k1", "hash-b", 300)
        .await
        .unwrap();
    assert_eq!(r4, IdempotencyReserveResult::Acquired);
}

#[tokio::test]
async fn test_ssrf_and_header_validators() {
    // Forbidden IP ranges
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(10, 1, 2, 3))));
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(172, 16, 0, 1))));
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 10))));
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(
        169, 254, 169, 254
    ))));
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1))));
    assert!(is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0))));
    assert!(is_forbidden_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
    assert!(is_forbidden_ip(IpAddr::V6(
        "::ffff:127.0.0.1".parse().unwrap()
    )));
    assert!(is_forbidden_ip(IpAddr::V6(
        "::ffff:169.254.169.254".parse().unwrap()
    )));
    assert!(is_forbidden_ip(IpAddr::V6("fe80::1".parse().unwrap())));
    assert!(is_forbidden_ip(IpAddr::V6("fc00::1".parse().unwrap())));
    assert!(!is_forbidden_ip(IpAddr::V4(Ipv4Addr::new(
        93, 184, 216, 34
    ))));

    // URL validator rejects local when allow_private_urls = false
    assert!(
        validate_outbound_url("http://127.0.0.1:8080/hook", false)
            .await
            .is_err()
    );
    assert!(
        validate_outbound_url("http://169.254.169.254/latest", false)
            .await
            .is_err()
    );
    assert!(
        validate_outbound_url("http://localhost:3000/hook", false)
            .await
            .is_err()
    );
    assert!(
        validate_outbound_url("file:///etc/passwd", true)
            .await
            .is_err()
    );
    assert!(
        validate_outbound_url("ftp://93.184.216.34/a", true)
            .await
            .is_err()
    );

    // URL validator allows 127.0.0.1 when allow_private_urls = true
    let ok = validate_outbound_url("http://127.0.0.1:8080/hook", true)
        .await
        .unwrap();
    assert_eq!(ok.port, 8080);

    // Header validator
    let mut bad_crlf = HashMap::new();
    bad_crlf.insert("X-Test".to_string(), "val\r\nEvil: 1".to_string());
    assert!(validate_webhook_headers(&bad_crlf).is_err());

    let mut bad_reserved = HashMap::new();
    bad_reserved.insert("X-Webhook-Signature-256".to_string(), "spoof".to_string());
    assert!(validate_webhook_headers(&bad_reserved).is_err());

    let mut bad_host = HashMap::new();
    bad_host.insert("Host".to_string(), "evil.com".to_string());
    assert!(validate_webhook_headers(&bad_host).is_err());

    let mut good_headers = HashMap::new();
    good_headers.insert("Authorization".to_string(), "Bearer tok".to_string());
    good_headers.insert("X-Tenant-Id".to_string(), "t1".to_string());
    assert_eq!(validate_webhook_headers(&good_headers).unwrap().len(), 2);
}

#[test]
fn test_device_id_jid_normalization_and_sender_ref() {
    assert!(validate_device_id("dev-1.prod_01").is_ok());
    assert!(validate_device_id("").is_err());
    assert!(validate_device_id(".").is_err());
    assert!(validate_device_id("..").is_err());
    assert!(validate_device_id("../etc").is_err());
    assert!(validate_device_id("bad space").is_err());
    assert!(validate_device_id(&"a".repeat(65)).is_err());

    assert_eq!(
        normalize_jid("+62 812-3456-7890").unwrap(),
        "6281234567890@s.whatsapp.net"
    );
    assert_eq!(
        normalize_jid("120363012345678901").unwrap(),
        "120363012345678901@g.us"
    );
    assert_eq!(
        normalize_jid("628123456-1600000000").unwrap(),
        "628123456-1600000000@g.us"
    );
    assert_eq!(
        normalize_jid("628123456789@c.us").unwrap(),
        "628123456789@s.whatsapp.net"
    );
    assert_eq!(normalize_jid("12345@lid").unwrap(), "12345@lid");

    let sr = compute_sender_ref("dev-1", "2026-12-15T00:00:00Z", "628111@s.whatsapp.net");
    assert_eq!(sr.len(), 64);
}

#[test]
fn test_startup_auth_validation_and_constant_time_basic_auth() {
    let mut cfg = Config::default();
    assert!(cfg.validate_startup_auth().is_ok()); // 127.0.0.1 loopback allowed without auth

    cfg.host = "0.0.0.0".to_string();
    assert!(matches!(
        cfg.validate_startup_auth(),
        Err(AppError::Unauthorized(_))
    ));

    cfg.allow_unauthenticated = true;
    assert!(cfg.validate_startup_auth().is_ok());

    cfg.allow_unauthenticated = false;
    cfg.basic_auth = Some("admin:secret123, bot:pass456".to_string());
    assert!(cfg.validate_startup_auth().is_ok());
    assert!(cfg.verify_basic_auth("admin", "secret123").unwrap());
    assert!(cfg.verify_basic_auth("bot", "pass456").unwrap());
    assert!(!cfg.verify_basic_auth("admin", "wrong").unwrap());
    assert!(!cfg.verify_basic_auth("unknown", "secret123").unwrap());
}

#[tokio::test]
async fn test_concurrent_file_wal_claim_no_database_locked() {
    let dir = std::env::temp_dir().join(format!("rust-wa-conc-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let db_file = dir.join("concurrent.db");
    let pool = create_pool(db_file.to_str().unwrap()).await.unwrap();

    // Seed 1 blast with 2 recipients + 1 due schedule
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-conc".to_string(),
            device_id: "dev-1".to_string(),
            account: "628111@s.whatsapp.net".to_string(),
            name: "Concurrent".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![
                BlastRecipientInput {
                    row_num: 1,
                    phone: "62801".to_string(),
                    resolved_jid: "62801@s.whatsapp.net".to_string(),
                    message: "Hi 1".to_string(),
                },
                BlastRecipientInput {
                    row_num: 2,
                    phone: "62802".to_string(),
                    resolved_jid: "62802@s.whatsapp.net".to_string(),
                    message: "Hi 2".to_string(),
                },
            ],
        },
    )
    .await
    .unwrap();

    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sch-conc".to_string(),
            device_id: "dev-2".to_string(),
            account: "628333@s.whatsapp.net".to_string(),
            recipient: "628222@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"hi"}"#.to_string(),
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    // Barrier so all 8 tasks hit the 8-connection WAL pool simultaneously
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(8));
    let mut blast_handles = Vec::new();
    for _ in 0..8 {
        let p = pool.clone();
        let b = barrier.clone();
        blast_handles.push(tokio::spawn(async move {
            b.wait().await;
            BlastRepo::claim_next_due(&p, "2026-01-01T00:01:00Z").await
        }));
    }

    let mut blast_winners = 0usize;
    for h in blast_handles {
        let res = h
            .await
            .unwrap()
            .expect("blast claim must not fail with database is locked");
        if res.is_some() {
            blast_winners += 1;
        }
    }
    assert_eq!(blast_winners, 1);

    let barrier2 = std::sync::Arc::new(tokio::sync::Barrier::new(8));
    let mut sched_handles = Vec::new();
    for i in 0..8 {
        let p = pool.clone();
        let b = barrier2.clone();
        sched_handles.push(tokio::spawn(async move {
            b.wait().await;
            ScheduleRepo::claim_due_one(&p, "2026-01-01T00:01:00Z", &format!("MSG-{i}")).await
        }));
    }

    let mut sched_winners = 0usize;
    for h in sched_handles {
        let res = h
            .await
            .unwrap()
            .expect("schedule claim must not fail with database is locked");
        if res.is_some() {
            sched_winners += 1;
        }
    }
    assert_eq!(sched_winners, 1);

    pool.close().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_cancel_for_device_clears_sending_and_unblocks_sibling_slot() {
    let pool = create_in_memory_pool().await.unwrap();

    // Blast on dev-1 sharing account 628111@s.whatsapp.net
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-dev1".to_string(),
            device_id: "dev-1".to_string(),
            account: "628111@s.whatsapp.net".to_string(),
            name: "Dev1 Blast".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h1".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![
                BlastRecipientInput {
                    row_num: 1,
                    phone: "62801".to_string(),
                    resolved_jid: "62801@s.whatsapp.net".to_string(),
                    message: "Hi 1".to_string(),
                },
                BlastRecipientInput {
                    row_num: 2,
                    phone: "62802".to_string(),
                    resolved_jid: "62802@s.whatsapp.net".to_string(),
                    message: "Hi 2".to_string(),
                },
            ],
        },
    )
    .await
    .unwrap();

    // Sibling blast on dev-2 sharing the SAME WhatsApp account
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-dev2".to_string(),
            device_id: "dev-2".to_string(),
            account: "628111@s.whatsapp.net".to_string(),
            name: "Dev2 Blast".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h2".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:05:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![BlastRecipientInput {
                row_num: 1,
                phone: "62803".to_string(),
                resolved_jid: "62803@s.whatsapp.net".to_string(),
                message: "Hi 3".to_string(),
            }],
        },
    )
    .await
    .unwrap();

    // Claim row 1 on dev-1 -> sending = 1
    let claimed = BlastRepo::claim_next_due(&pool, "2026-01-01T00:06:00Z")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.blast.id, "blast-dev1");
    assert_eq!(claimed.blast.sending, 1);

    // Sibling dev-2 is blocked while dev-1 has sending = 1
    assert!(
        BlastRepo::claim_next_due(&pool, "2026-01-01T00:06:00Z")
            .await
            .unwrap()
            .is_none()
    );

    // Teardown dev-1 mid-send
    let cancelled_count = BlastRepo::cancel_for_device(&pool, "dev-1").await.unwrap();
    assert_eq!(cancelled_count, 1);

    let b1 = BlastRepo::get(&pool, "dev-1", "blast-dev1").await.unwrap();
    assert_eq!(b1.status, "cancelled");
    assert_eq!(b1.sending, 0);
    assert_eq!(b1.pending, 0);
    assert_eq!(b1.unknown, 1);
    assert_eq!(b1.cancelled, 1);

    let rec_list =
        BlastRepo::list_recipients(&pool, "dev-1", "blast-dev1", &BlastListFilter::default())
            .await
            .unwrap();
    assert_eq!(rec_list.data[0].status, "unknown");
    assert_eq!(rec_list.data[1].status, "cancelled");

    // Sibling slot dev-2 is now unblocked and claims cleanly!
    let sibling_claim = BlastRepo::claim_next_due(&pool, "2026-01-01T00:06:00Z")
        .await
        .unwrap()
        .expect("sibling slot sharing account must be unblocked after cancel_for_device");
    assert_eq!(sibling_claim.blast.id, "blast-dev2");
    assert_eq!(sibling_claim.blast.device_id, "dev-2");
}

fn sample_msg(device_id: &str, chat_jid: &str, id: &str, ts: &str, content: &str, is_from_me: bool) -> UpsertMessageParams {
    UpsertMessageParams {
        id: id.to_string(),
        chat_jid: chat_jid.to_string(),
        device_id: device_id.to_string(),
        sender: chat_jid.to_string(),
        sender_name: "Sender".to_string(),
        content: content.to_string(),
        timestamp: ts.to_string(),
        is_from_me,
        media_type: String::new(),
        filename: String::new(),
        mime_type: String::new(),
        url: String::new(),
        direct_path: String::new(),
        media_key: None,
        file_sha256: None,
        file_enc_sha256: None,
        file_length: 0,
        context_metadata: String::new(),
    }
}

#[tokio::test]
async fn test_bounded_list_for_chat_reactions_edits_across_shared_message_id() {
    let pool = create_in_memory_pool().await.unwrap();
    let chat1 = "6280000001@s.whatsapp.net";
    let chat2 = "6280000002@s.whatsapp.net";

    MessageRepo::upsert(&pool, sample_msg("dev-1", chat1, "SHARED-ID", "2026-12-15T10:00:00Z", "chat1-older", false))
        .await
        .unwrap();
    MessageRepo::upsert(&pool, sample_msg("dev-1", chat1, "CHAT1-NEW", "2026-12-15T10:05:00Z", "chat1-newer", false))
        .await
        .unwrap();
    MessageRepo::upsert(&pool, sample_msg("dev-1", chat2, "SHARED-ID", "2026-12-15T10:01:00Z", "chat2-msg", false))
        .await
        .unwrap();

    // Same message_id, reactor_jid, and edit_event_id across two distinct chats
    let reactor = "628999@s.whatsapp.net";
    MessageRepo::upsert_reaction(
        &pool,
        UpsertReactionParams {
            device_id: "dev-1".to_string(),
            chat_jid: chat1.to_string(),
            message_id: "SHARED-ID".to_string(),
            reactor_jid: reactor.to_string(),
            emoji: "👍".to_string(),
            is_from_me: false,
            reaction_timestamp: "2026-12-15T10:02:00Z".to_string(),
        },
    )
    .await
    .unwrap();
    MessageRepo::upsert_reaction(
        &pool,
        UpsertReactionParams {
            device_id: "dev-1".to_string(),
            chat_jid: chat2.to_string(),
            message_id: "SHARED-ID".to_string(),
            reactor_jid: reactor.to_string(),
            emoji: "🔥".to_string(),
            is_from_me: false,
            reaction_timestamp: "2026-12-15T10:03:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    MessageRepo::record_edit(
        &pool,
        RecordEditParams {
            device_id: "dev-1".to_string(),
            chat_jid: chat1.to_string(),
            original_message_id: "SHARED-ID".to_string(),
            edit_event_id: "EDIT-SHARED".to_string(),
            editor: chat1.to_string(),
            new_content: "chat1-edited".to_string(),
            edited_at: "2026-12-15T10:04:00Z".to_string(),
        },
    )
    .await
    .unwrap();
    MessageRepo::record_edit(
        &pool,
        RecordEditParams {
            device_id: "dev-1".to_string(),
            chat_jid: chat2.to_string(),
            original_message_id: "SHARED-ID".to_string(),
            edit_event_id: "EDIT-SHARED".to_string(),
            editor: chat2.to_string(),
            new_content: "chat2-edited".to_string(),
            edited_at: "2026-12-15T10:04:30Z".to_string(),
        },
    )
    .await
    .unwrap();

    // Paginate chat1 with limit = 1 -> page 0 gets CHAT1-NEW (no reactions/edits)
    let page0 = MessageRepo::list_for_chat(
        &pool,
        "dev-1",
        chat1,
        &ChatMessagesFilter {
            limit: Some(1),
            offset: Some(0),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page0.pagination.total, 2);
    assert_eq!(page0.data.len(), 1);
    assert_eq!(page0.data[0].id, "CHAT1-NEW");
    assert!(page0.data[0].reactions.is_empty());
    assert!(page0.data[0].edits.is_empty());

    // Page 1 gets SHARED-ID with only chat1's reaction & edit
    let page1 = MessageRepo::list_for_chat(
        &pool,
        "dev-1",
        chat1,
        &ChatMessagesFilter {
            limit: Some(1),
            offset: Some(1),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page1.data.len(), 1);
    assert_eq!(page1.data[0].id, "SHARED-ID");
    assert_eq!(page1.data[0].reactions.len(), 1);
    assert_eq!(page1.data[0].reactions[0].emoji, "👍");
    assert_eq!(page1.data[0].edits.len(), 1);
    assert_eq!(page1.data[0].edits[0].new_content, "chat1-edited");

    // chat2 gets its own independent reaction & edit
    let chat2_msgs = MessageRepo::list_for_chat(&pool, "dev-1", chat2, &ChatMessagesFilter::default())
        .await
        .unwrap();
    assert_eq!(chat2_msgs.data[0].reactions[0].emoji, "🔥");
    assert_eq!(chat2_msgs.data[0].edits[0].new_content, "chat2-edited");
}

#[tokio::test]
async fn test_cascade_deletes_and_clear_session_data() {
    let pool = create_in_memory_pool().await.unwrap();

    for dev_id in ["dev-1", "dev-2"] {
        DeviceRepo::create(
            &pool,
            CreateDeviceParams {
                device_id: dev_id.to_string(),
                display_name: dev_id.to_string(),
                webhook_url: Some("https://example.com/hook".to_string()),
                webhook_secret: "sec".to_string(),
                webhook_events: String::new(),
                webhook_headers: String::new(),
                webhook_insecure_skip_verify: false,
            },
        )
        .await
        .unwrap();
        DeviceRepo::update_identity(&pool, dev_id, &format!("{dev_id}@s.whatsapp.net"), "", "User")
            .await
            .unwrap();
        ChatRepo::upsert(
            &pool,
            UpsertChatParams {
                jid: "62801@s.whatsapp.net".to_string(),
                device_id: dev_id.to_string(),
                name: Some("Alice".to_string()),
                last_message_time: "2026-12-15T10:00:00Z".to_string(),
                unread_delta: 1,
            },
        )
        .await
        .unwrap();
        MessageRepo::upsert(
            &pool,
            sample_msg(dev_id, "62801@s.whatsapp.net", "MSG-1", "2026-12-15T10:00:00Z", "hi", false),
        )
        .await
        .unwrap();
        MessageRepo::upsert_reaction(
            &pool,
            UpsertReactionParams {
                device_id: dev_id.to_string(),
                chat_jid: "62801@s.whatsapp.net".to_string(),
                message_id: "MSG-1".to_string(),
                reactor_jid: "62801@s.whatsapp.net".to_string(),
                emoji: "❤️".to_string(),
                is_from_me: false,
                reaction_timestamp: "2026-12-15T10:01:00Z".to_string(),
            },
        )
        .await
        .unwrap();
        MessageRepo::record_edit(
            &pool,
            RecordEditParams {
                device_id: dev_id.to_string(),
                chat_jid: "62801@s.whatsapp.net".to_string(),
                original_message_id: "MSG-1".to_string(),
                edit_event_id: "E-1".to_string(),
                editor: "62801@s.whatsapp.net".to_string(),
                new_content: "hi2".to_string(),
                edited_at: "2026-12-15T10:02:00Z".to_string(),
            },
        )
        .await
        .unwrap();
        ContactRepo::upsert(
            &pool,
            dev_id,
            &ContactEntry {
                jid: "62801@s.whatsapp.net".to_string(),
                name: Some("Alice".to_string()),
                push_name: Some("Al".to_string()),
                phone: Some("62801".to_string()),
            },
        )
        .await
        .unwrap();
    }

    // 1. MessageRepo::delete_message cleans reactions + edits for that message only
    MessageRepo::upsert(
        &pool,
        sample_msg("dev-1", "62802@s.whatsapp.net", "MSG-1", "2026-12-15T10:00:00Z", "other-chat", false),
    )
    .await
    .unwrap();
    MessageRepo::upsert_reaction(
        &pool,
        UpsertReactionParams {
            device_id: "dev-1".to_string(),
            chat_jid: "62802@s.whatsapp.net".to_string(),
            message_id: "MSG-1".to_string(),
            reactor_jid: "62802@s.whatsapp.net".to_string(),
            emoji: "😂".to_string(),
            is_from_me: false,
            reaction_timestamp: "2026-12-15T10:01:00Z".to_string(),
        },
    )
    .await
    .unwrap();
    MessageRepo::delete_message(&pool, "dev-1", "62801@s.whatsapp.net", "MSG-1")
        .await
        .unwrap();

    let r_cnt: i64 = sqlx::query(
        "SELECT COUNT(*) AS cnt FROM message_reactions WHERE device_id = 'dev-1' AND chat_jid = '62801@s.whatsapp.net'",
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .try_get("cnt")
    .unwrap();
    let e_cnt: i64 = sqlx::query(
        "SELECT COUNT(*) AS cnt FROM message_edits WHERE device_id = 'dev-1' AND chat_jid = '62801@s.whatsapp.net'",
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .try_get("cnt")
    .unwrap();
    assert_eq!(r_cnt, 0);
    assert_eq!(e_cnt, 0);
    // Sibling chat with same MSG-1 is preserved
    let sib_r_cnt: i64 = sqlx::query(
        "SELECT COUNT(*) AS cnt FROM message_reactions WHERE device_id = 'dev-1' AND chat_jid = '62802@s.whatsapp.net'",
    )
    .fetch_one(&pool)
    .await
    .unwrap()
    .try_get("cnt")
    .unwrap();
    assert_eq!(sib_r_cnt, 1);

    // 2. DeviceRepo::clear_device_session_data clears session data + identity for dev-1 only
    DeviceRepo::clear_device_session_data(&pool, "dev-1").await.unwrap();
    let dev1 = DeviceRepo::get(&pool, "dev-1").await.unwrap();
    assert!(dev1.jid.is_empty());
    assert_eq!(dev1.webhook_url.as_deref(), Some("https://example.com/hook"));
    assert!(ContactRepo::list_for_device(&pool, "dev-1").await.unwrap().is_empty());
    assert_eq!(ChatRepo::list(&pool, "dev-1", &ChatListFilter::default()).await.unwrap().pagination.total, 0);
    // dev-2 session data untouched
    assert_eq!(ContactRepo::list_for_device(&pool, "dev-2").await.unwrap().len(), 1);

    // 3. DeviceRepo::delete removes all dev-2 tables including schedules, webhooks, blasts, idempotency
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sch-del".to_string(),
            device_id: "dev-2".to_string(),
            account: "dev-2@s.whatsapp.net".to_string(),
            recipient: "62801@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: "{}".to_string(),
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();
    WebhookRepo::enqueue(
        &pool,
        CreateWebhookDeliveryInput {
            id: "wh-del".to_string(),
            device_id: "dev-2".to_string(),
            event_type: "message".to_string(),
            target_url: "https://example.com/wh".to_string(),
            payload_json: "{}".to_string(),
            max_attempts: 3,
            next_attempt_at: "2026-01-01T00:00:00Z".to_string(),
        },
    )
    .await
    .unwrap();
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-del".to_string(),
            device_id: "dev-2".to_string(),
            account: "dev-2@s.whatsapp.net".to_string(),
            name: "Del".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![BlastRecipientInput {
                row_num: 1,
                phone: "62801".to_string(),
                resolved_jid: "62801@s.whatsapp.net".to_string(),
                message: "hi".to_string(),
            }],
        },
    )
    .await
    .unwrap();
    IdempotencyRepo::check_and_reserve(&pool, "send:dev-2", "k1", "h1", 300)
        .await
        .unwrap();
    IdempotencyRepo::check_and_reserve(&pool, "blast:dev-2", "k2", "h2", 300)
        .await
        .unwrap();
    IdempotencyRepo::check_and_reserve(&pool, "send:dev-1", "k1", "h1", 300)
        .await
        .unwrap();

    assert!(DeviceRepo::delete(&pool, "dev-2").await.unwrap());

    for (table, sql) in [
        ("devices", "SELECT COUNT(*) AS cnt FROM devices WHERE device_id = 'dev-2'"),
        ("chats", "SELECT COUNT(*) AS cnt FROM chats WHERE device_id = 'dev-2'"),
        ("messages", "SELECT COUNT(*) AS cnt FROM messages WHERE device_id = 'dev-2'"),
        ("message_reactions", "SELECT COUNT(*) AS cnt FROM message_reactions WHERE device_id = 'dev-2'"),
        ("message_edits", "SELECT COUNT(*) AS cnt FROM message_edits WHERE device_id = 'dev-2'"),
        ("contacts", "SELECT COUNT(*) AS cnt FROM contacts WHERE device_id = 'dev-2'"),
        ("scheduled_sends", "SELECT COUNT(*) AS cnt FROM scheduled_sends WHERE device_id = 'dev-2'"),
        ("webhook_deliveries", "SELECT COUNT(*) AS cnt FROM webhook_deliveries WHERE device_id = 'dev-2'"),
        ("blasts", "SELECT COUNT(*) AS cnt FROM blasts WHERE device_id = 'dev-2'"),
        ("blast_recipients", "SELECT COUNT(*) AS cnt FROM blast_recipients WHERE blast_id = 'blast-del'"),
        ("idempotency_keys", "SELECT COUNT(*) AS cnt FROM idempotency_keys WHERE scope IN ('send:dev-2', 'blast:dev-2')"),
    ] {
        let cnt: i64 = sqlx::query(sql)
            .fetch_one(&pool)
            .await
            .unwrap()
            .try_get("cnt")
            .unwrap();
        assert_eq!(cnt, 0, "expected 0 orphan rows in {table}");
    }
    // dev-1 idempotency key remains intact
    let dev1_idemp: i64 = sqlx::query("SELECT COUNT(*) AS cnt FROM idempotency_keys WHERE scope = 'send:dev-1'")
        .fetch_one(&pool)
        .await
        .unwrap()
        .try_get("cnt")
        .unwrap();
    assert_eq!(dev1_idemp, 1);
}

#[tokio::test]
async fn test_contact_repo_crud() {
    let pool = create_in_memory_pool().await.unwrap();

    ContactRepo::upsert_many(
        &pool,
        "dev-1",
        &[
            ContactEntry {
                jid: "62802@s.whatsapp.net".to_string(),
                name: Some("Bob".to_string()),
                push_name: None,
                phone: Some("62802".to_string()),
            },
            ContactEntry {
                jid: "62801@s.whatsapp.net".to_string(),
                name: Some("Alice".to_string()),
                push_name: Some("Ali".to_string()),
                phone: Some("62801".to_string()),
            },
        ],
    )
    .await
    .unwrap();

    // Partial upsert preserves existing non-empty fields
    ContactRepo::upsert(
        &pool,
        "dev-1",
        &ContactEntry {
            jid: "62801@s.whatsapp.net".to_string(),
            name: None,
            push_name: Some("Alice Updated".to_string()),
            phone: None,
        },
    )
    .await
    .unwrap();

    let list = ContactRepo::list_for_device(&pool, "dev-1").await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].jid, "62801@s.whatsapp.net");
    assert_eq!(list[0].name.as_deref(), Some("Alice"));
    assert_eq!(list[0].push_name.as_deref(), Some("Alice Updated"));
    assert_eq!(list[0].phone.as_deref(), Some("62801"));

    assert!(ContactRepo::delete(&pool, "dev-1", "62802@s.whatsapp.net").await.unwrap());
    assert!(!ContactRepo::delete(&pool, "dev-1", "62802@s.whatsapp.net").await.unwrap());
    assert_eq!(ContactRepo::list_for_device(&pool, "dev-1").await.unwrap().len(), 1);
    assert_eq!(ContactRepo::delete_for_device(&pool, "dev-1").await.unwrap(), 1);
    assert!(ContactRepo::list_for_device(&pool, "dev-1").await.unwrap().is_empty());
}

#[tokio::test]
async fn test_schedule_and_blast_shared_account_lock_and_cooldown() {
    let pool = create_in_memory_pool().await.unwrap();
    let account = "628111@s.whatsapp.net";

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-shared".to_string(),
            device_id: "dev-1".to_string(),
            account: account.to_string(),
            name: "Shared".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![BlastRecipientInput {
                row_num: 1,
                phone: "62801".to_string(),
                resolved_jid: "62801@s.whatsapp.net".to_string(),
                message: "hi".to_string(),
            }],
        },
    )
    .await
    .unwrap();

    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sch-shared".to_string(),
            device_id: "dev-2".to_string(),
            account: account.to_string(),
            recipient: "62802@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"hi"}"#.to_string(),
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Daily,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    // 1. Blast sending = 1 blocks ScheduleRepo::claim_due_one on same account
    let claimed_blast = BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:00Z")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed_blast.blast.id, "blast-shared");
    assert!(
        ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:01:00Z", "MSG-1")
            .await
            .unwrap()
            .is_none()
    );

    // Finish blast with cooldown until 00:01:05Z -> ScheduleRepo still blocked by cooldown
    BlastRepo::finish_recipient(
        &pool,
        "blast-shared",
        1,
        account,
        RecipientFinishOutcome::Sent {
            message_id: "B-1".to_string(),
            sent_at: "2026-01-01T00:01:00Z".to_string(),
        },
        "2026-01-01T00:01:05Z",
    )
    .await
    .unwrap();
    assert!(
        ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:01:03Z", "MSG-1")
            .await
            .unwrap()
            .is_none()
    );

    // After cooldown expires, schedule claims cleanly
    let claimed_sched = ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:01:06Z", "MSG-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed_sched.id, "sch-shared");

    // 2. Running schedule blocks BlastRepo::claim_next_due on same account
    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-shared-2".to_string(),
            device_id: "dev-1".to_string(),
            account: account.to_string(),
            name: "Shared 2".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h2".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![BlastRecipientInput {
                row_num: 1,
                phone: "62803".to_string(),
                resolved_jid: "62803@s.whatsapp.net".to_string(),
                message: "hi".to_string(),
            }],
        },
    )
    .await
    .unwrap();
    assert!(
        BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:10Z")
            .await
            .unwrap()
            .is_none()
    );

    // Finish schedule and record cooldown via ScheduleRepo::record_account_cooldown
    ScheduleRepo::mark_occurrence_sent(&pool, "sch-shared", Some("2026-01-01T00:01:10Z"), "pending")
        .await
        .unwrap();
    ScheduleRepo::record_account_cooldown(&pool, account, "2026-01-01T00:01:15Z")
        .await
        .unwrap();
    // Recording an earlier cooldown must not shrink the existing later cooldown
    ScheduleRepo::record_account_cooldown(&pool, account, "2026-01-01T00:01:12Z")
        .await
        .unwrap();

    assert!(
        ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:01:13Z", "MSG-2")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:13Z")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        ScheduleRepo::claim_due_one(&pool, "2026-01-01T00:01:16Z", "MSG-2")
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn test_message_upsert_returning_inserted_dedups_unread_count() {
    let pool = create_in_memory_pool().await.unwrap();
    let chat_jid = "6280000001@s.whatsapp.net";

    let first_inserted = MessageRepo::upsert_returning_inserted(
        &pool,
        sample_msg("dev-1", chat_jid, "DEDUP-1", "2026-12-15T10:00:00Z", "hello", false),
    )
    .await
    .unwrap();
    assert!(first_inserted);
    ChatRepo::upsert(
        &pool,
        UpsertChatParams {
            jid: chat_jid.to_string(),
            device_id: "dev-1".to_string(),
            name: Some("User 1".to_string()),
            last_message_time: "2026-12-15T10:00:00Z".to_string(),
            unread_delta: if first_inserted { 1 } else { 0 },
        },
    )
    .await
    .unwrap();

    let second_inserted = MessageRepo::upsert_returning_inserted(
        &pool,
        sample_msg("dev-1", chat_jid, "DEDUP-1", "2026-12-15T10:00:00Z", "hello", false),
    )
    .await
    .unwrap();
    assert!(!second_inserted);
    ChatRepo::upsert(
        &pool,
        UpsertChatParams {
            jid: chat_jid.to_string(),
            device_id: "dev-1".to_string(),
            name: Some("User 1".to_string()),
            last_message_time: "2026-12-15T10:00:00Z".to_string(),
            unread_delta: if second_inserted { 1 } else { 0 },
        },
    )
    .await
    .unwrap();

    let chat = ChatRepo::get_optional(&pool, "dev-1", chat_jid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(chat.unread_count, 1);
}

#[tokio::test]
async fn test_ssrf_ipv6_nat64_teredo_doc_and_classified_errors() {
    // NAT64 well-known (64:ff9b::/96), NAT64 local-use (64:ff9b:1::/48), Teredo (2001::/32), Documentation (2001:db8::/32)
    assert!(is_forbidden_ip(IpAddr::V6("64:ff9b::127.0.0.1".parse().unwrap())));
    assert!(is_forbidden_ip(IpAddr::V6("64:ff9b::1".parse().unwrap())));
    assert!(is_forbidden_ip(IpAddr::V6("64:ff9b:1::1".parse().unwrap())));
    assert!(is_forbidden_ip(IpAddr::V6("2001::1".parse().unwrap())));
    assert!(is_forbidden_ip(IpAddr::V6("2001:0:4136:e378:8000:63bf:3fff:fdd2".parse().unwrap())));
    assert!(is_forbidden_ip(IpAddr::V6("2001:db8::1".parse().unwrap())));
    assert!(!is_forbidden_ip(IpAddr::V6("2606:4700:4700::1111".parse().unwrap())));

    let invalid = validate_outbound_url_classified("ftp://example.com/file", false)
        .await
        .unwrap_err();
    assert_eq!(invalid.kind, OutboundUrlErrorKind::InvalidUrl);
    assert!(!invalid.is_retryable());

    let policy_ip = validate_outbound_url_classified("http://[64:ff9b::127.0.0.1]/hook", false)
        .await
        .unwrap_err();
    assert_eq!(policy_ip.kind, OutboundUrlErrorKind::PolicyViolation);
    assert!(!policy_ip.is_retryable());

    let policy_host = validate_outbound_url_classified("http://localhost:8080/hook", false)
        .await
        .unwrap_err();
    assert_eq!(policy_host.kind, OutboundUrlErrorKind::PolicyViolation);
    assert!(!policy_host.is_retryable());

    let dns_err = validate_outbound_url_classified("https://nonexistent.invalid.test.localdomain.example/hook", false)
        .await
        .unwrap_err();
    assert_eq!(dns_err.kind, OutboundUrlErrorKind::TransientDns);
    assert!(dns_err.is_retryable());
}

#[test]
fn test_timestamp_formatting_normalized_utc_z() {
    let dt: DateTime<Utc> = Utc.with_ymd_and_hms(2026, 12, 16, 1, 2, 3).unwrap();
    let formatted = format_rfc3339_utc(dt);
    assert_eq!(formatted, "2026-12-16T01:02:03Z");

    let now = now_rfc3339();
    assert_eq!(now.len(), 20);
    assert!(now.ends_with('Z'));
    assert!(!now.contains('.'));
}

#[tokio::test]
async fn test_migration_0002_preserves_existing_rows_and_rebuilds_pks() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();

    sqlx::raw_sql(include_str!("../migrations/0001_initial_schema.sql"))
        .execute(&pool)
        .await
        .unwrap();

    sqlx::query(
        "INSERT INTO message_reactions (message_id, chat_jid, device_id, reactor_jid, emoji, is_from_me, reaction_timestamp, created_at, updated_at)
         VALUES ('M1', 'chat1@s.whatsapp.net', 'dev-1', 'u1@s.whatsapp.net', '👍', 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO message_edits (original_message_id, edit_event_id, chat_jid, device_id, editor, previous_content, new_content, edited_at, created_at)
         VALUES ('M1', 'E1', 'chat1@s.whatsapp.net', 'dev-1', 'u1@s.whatsapp.net', 'old', 'new', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();

    sqlx::raw_sql(include_str!("../migrations/0002_schema_hardening.sql"))
        .execute(&pool)
        .await
        .unwrap();

    // Existing rows are preserved and now a second chat with the same message_id/reactor_jid/edit_event_id can coexist
    MessageRepo::upsert_reaction(
        &pool,
        UpsertReactionParams {
            device_id: "dev-1".to_string(),
            chat_jid: "chat2@s.whatsapp.net".to_string(),
            message_id: "M1".to_string(),
            reactor_jid: "u1@s.whatsapp.net".to_string(),
            emoji: "🎉".to_string(),
            is_from_me: false,
            reaction_timestamp: "2026-01-01T00:01:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    MessageRepo::record_edit(
        &pool,
        RecordEditParams {
            device_id: "dev-1".to_string(),
            chat_jid: "chat2@s.whatsapp.net".to_string(),
            original_message_id: "M1".to_string(),
            edit_event_id: "E1".to_string(),
            editor: "u1@s.whatsapp.net".to_string(),
            new_content: "new2".to_string(),
            edited_at: "2026-01-01T00:01:00Z".to_string(),
        },
    )
    .await
    .unwrap();

    let react_cnt: i64 = sqlx::query("SELECT COUNT(*) AS cnt FROM message_reactions")
        .fetch_one(&pool)
        .await
        .unwrap()
        .try_get("cnt")
        .unwrap();
    let edit_cnt: i64 = sqlx::query("SELECT COUNT(*) AS cnt FROM message_edits")
        .fetch_one(&pool)
        .await
        .unwrap()
        .try_get("cnt")
        .unwrap();
    assert_eq!(react_cnt, 2);
    assert_eq!(edit_cnt, 2);
}

#[tokio::test]
async fn test_cancel_for_device_vs_finish_recipient_does_not_double_count() {
    let pool = create_in_memory_pool().await.unwrap();
    let account = "628111@s.whatsapp.net";

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-teardown-race".to_string(),
            device_id: "dev-1".to_string(),
            account: account.to_string(),
            name: "Teardown Race".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h-race".to_string(),
            interval_seconds: 5,
            scheduled_at: "2026-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: vec![
                BlastRecipientInput {
                    row_num: 1,
                    phone: "62801".to_string(),
                    resolved_jid: "62801@s.whatsapp.net".to_string(),
                    message: "hi 1".to_string(),
                },
                BlastRecipientInput {
                    row_num: 2,
                    phone: "62802".to_string(),
                    resolved_jid: "62802@s.whatsapp.net".to_string(),
                    message: "hi 2".to_string(),
                },
            ],
        },
    )
    .await
    .unwrap();

    let claimed = BlastRepo::claim_next_due(&pool, "2026-01-01T00:01:00Z")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(claimed.recipient.row_num, 1);

    // Device logs out / tears down while row 1 is mid-dispatch
    BlastRepo::cancel_for_device(&pool, "dev-1").await.unwrap();

    // In-flight BlastWorker::step completes and calls finish_recipient for row 1
    let after = BlastRepo::finish_recipient(
        &pool,
        "blast-teardown-race",
        1,
        account,
        RecipientFinishOutcome::Failed {
            error: "device not logged in".to_string(),
        },
        "2026-01-01T00:01:05Z",
    )
    .await
    .unwrap();

    let total_counted = after.sent + after.failed + after.unknown + after.cancelled;
    let recips = BlastRepo::list_recipients(
        &pool,
        "dev-1",
        "blast-teardown-race",
        &BlastListFilter::default(),
    )
    .await
    .unwrap();
    assert_eq!(
        total_counted,
        recips.data.len() as i64,
        "blast counters double-counted after cancel_for_device + finish_recipient race: sent={}, failed={}, unknown={}, cancelled={}",
        after.sent,
        after.failed,
        after.unknown,
        after.cancelled
    );
}
