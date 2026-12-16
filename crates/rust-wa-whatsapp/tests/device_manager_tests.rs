use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use rust_wa_core::config::Config;
use rust_wa_core::db::chats::ChatRepo;
use rust_wa_core::db::contacts::ContactRepo;
use rust_wa_core::db::devices::DeviceRepo;
use rust_wa_core::db::messages::MessageRepo;
use rust_wa_core::db::pool::create_in_memory_pool;
use rust_wa_core::domain::{
    AvatarResult, BackendEvent, BusinessProfileResult, ChatPresenceAction, ContactEntry,
    CreateDeviceRequest, DownloadedMedia, JoinRequestEntry, MediaDownloadRef, MediaKind,
    MessageEventPayload, MessageTargetContext, NewsletterInfoResult, NewsletterMessageResult,
    ParticipantAction, SendMediaCmd, SendTextCmd, UpdateDeviceWebhookRequest,
};
use rust_wa_core::error::AppError;
use rust_wa_whatsapp::{DeviceManager, MockWhatsAppBackend};
use uuid::Uuid;

fn test_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-wa-m2-test-{label}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

fn test_config(storage_dir: PathBuf, allow_private_urls: bool) -> Arc<Config> {
    Arc::new(Config {
        storage_dir,
        allow_private_urls,
        ..Config::default()
    })
}

async fn wait_for_condition<F, Fut>(mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..50 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("condition was not satisfied within timeout");
}

#[tokio::test]
async fn multi_account_qr_and_pair_code_login_and_boot_restore() {
    let dir = test_temp_dir("login-boot");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), Arc::clone(&cfg), backend.clone());

    manager.boot().await.expect("boot");

    // 1. Create device A and run QR login flow
    let dev_a = manager
        .create_device(CreateDeviceRequest {
            device_id: Some("acct-a".to_string()),
            display_name: Some("Account A".to_string()),
            ..Default::default()
        })
        .await
        .expect("create acct-a");
    assert_eq!(dev_a.device_id, "acct-a");
    assert!(!dev_a.is_logged_in);

    let qr = manager.login_qr("acct-a").await.expect("login_qr");
    assert!(qr.qr_code.starts_with("2@mock-qr-acct-a-"));
    assert!(qr.qr_image_base64.starts_with("data:image/png;base64,"));
    let raw_b64 = qr
        .qr_image_base64
        .strip_prefix("data:image/png;base64,")
        .expect("data uri prefix");
    let png_bytes = base64::engine::general_purpose::STANDARD
        .decode(raw_b64)
        .expect("valid base64 png");
    assert!(png_bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    backend
        .simulate_qr_scan("acct-a", "628111111111", "Alice")
        .await
        .expect("simulate qr scan");

    // Wait for event bridge to persist identity in SQLite
    wait_for_condition(|| async {
        DeviceRepo::get(&pool, "acct-a")
            .await
            .map(|r| r.jid == "628111111111@s.whatsapp.net" && r.push_name == "Alice")
            .unwrap_or(false)
    })
    .await;

    let info_a = manager.get_device("acct-a").await.expect("get acct-a");
    assert!(info_a.is_logged_in);
    assert!(info_a.is_connected);
    assert_eq!(info_a.jid, "628111111111@s.whatsapp.net");
    assert!(info_a.sender_ref.is_some());

    // 2. Create device B and run phone pairing code flow
    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("acct-b".to_string()),
            display_name: Some("Account B".to_string()),
            ..Default::default()
        })
        .await
        .expect("create acct-b");

    let code = manager
        .login_with_code("acct-b", "+628222222222")
        .await
        .expect("login_with_code");
    assert!(code.starts_with("PAIR"));

    backend
        .simulate_pair_code_complete("acct-b", "628222222222", "Bob")
        .await
        .expect("simulate pair code");

    wait_for_condition(|| async {
        DeviceRepo::get(&pool, "acct-b")
            .await
            .map(|r| r.jid == "628222222222@s.whatsapp.net" && r.push_name == "Bob")
            .unwrap_or(false)
    })
    .await;

    // 3. Add an unpaired device C so we verify boot auto-reconnects paired devices only
    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("acct-c".to_string()),
            display_name: Some("Account C (unpaired)".to_string()),
            ..Default::default()
        })
        .await
        .expect("create acct-c");

    // 4. Re-boot a fresh DeviceManager against the same SQLite DB -> restores all 3 slots
    //    and automatically reconnects paired devices (acct-a, acct-b) while leaving acct-c disconnected.
    manager.shutdown_all().await;
    let backend2 = Arc::new(MockWhatsAppBackend::new());
    let manager2 = DeviceManager::new(pool.clone(), Arc::clone(&cfg), backend2.clone());
    manager2.boot().await.expect("second boot");

    let devices = manager2.list_devices().await.expect("list_devices");
    assert_eq!(devices.len(), 3);
    assert!(backend2.get_device("acct-a").await.is_some());
    assert!(backend2.get_device("acct-b").await.is_some());
    assert!(backend2.get_device("acct-c").await.is_some());

    let restored_a = manager2.status("acct-a").await.expect("status acct-a");
    assert!(restored_a.is_connected);
    assert!(restored_a.is_logged_in);
    assert_eq!(restored_a.jid, "628111111111@s.whatsapp.net");

    let restored_b = manager2.status("acct-b").await.expect("status acct-b");
    assert!(restored_b.is_connected);
    assert!(restored_b.is_logged_in);
    assert_eq!(restored_b.jid, "628222222222@s.whatsapp.net");

    let restored_c = manager2.status("acct-c").await.expect("status acct-c");
    assert!(!restored_c.is_connected);
    assert!(!restored_c.is_logged_in);

    manager2.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn resolve_device_single_fallback_vs_required_vs_not_found_and_validation() {
    let dir = test_temp_dir("resolve");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), false);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool, cfg, backend);
    manager.boot().await.expect("boot");

    // 0 devices -> DEVICE_ID_REQUIRED
    let err = manager.resolve_device(None).await.err().expect("err");
    assert!(matches!(err, AppError::DeviceIdRequired));

    // Invalid device_id path traversal rejected
    for bad in [".", "..", "../etc", "foo/bar", "foo\\bar"] {
        let res = manager
            .create_device(CreateDeviceRequest {
                device_id: Some(bad.to_string()),
                ..Default::default()
            })
            .await;
        assert!(matches!(res, Err(AppError::InvalidRequest(_))));
        assert!(matches!(
            manager.resolve_device(Some(bad)).await,
            Err(AppError::InvalidRequest(_))
        ));
    }

    // proxy_url rejected
    let proxy_err = manager
        .create_device(CreateDeviceRequest {
            device_id: Some("d1".to_string()),
            proxy_url: Some("http://127.0.0.1:8080".to_string()),
            ..Default::default()
        })
        .await
        .expect_err("proxy_url must fail");
    assert!(matches!(proxy_err, AppError::InvalidRequest(_)));

    // SSRF loopback webhook rejected when allow_private_urls = false
    let ssrf_err = manager
        .create_device(CreateDeviceRequest {
            device_id: Some("d1".to_string()),
            webhook_url: Some("http://127.0.0.1:9999/hook".to_string()),
            ..Default::default()
        })
        .await
        .expect_err("loopback webhook must fail");
    assert!(matches!(ssrf_err, AppError::InvalidRequest(_)));

    // Create 1 valid device
    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("solo".to_string()),
            ..Default::default()
        })
        .await
        .expect("create solo");

    // Single-device convenience fallback succeeds
    let client = manager
        .resolve_device(None)
        .await
        .expect("single-device fallback");
    assert_eq!(client.device_id(), "solo");

    // Explicit unknown device -> DEVICE_NOT_FOUND
    let nf = manager
        .resolve_device(Some("missing"))
        .await
        .err()
        .expect("missing");
    assert!(matches!(nf, AppError::DeviceNotFound(_)));

    // Header injection rejected in webhook update
    let mut bad_headers = HashMap::new();
    bad_headers.insert("X-Test".to_string(), "val\r\nInjected: yes".to_string());
    let hdr_err = manager
        .update_webhook_config(
            "solo",
            UpdateDeviceWebhookRequest {
                webhook_url: None,
                webhook_secret: None,
                webhook_events: None,
                webhook_headers: Some(bad_headers),
                webhook_insecure_skip_verify: None,
            },
        )
        .await
        .expect_err("header injection must fail");
    assert!(matches!(hdr_err, AppError::InvalidRequest(_)));

    // Add 2nd device -> omitted device_id now returns DEVICE_ID_REQUIRED
    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("second".to_string()),
            ..Default::default()
        })
        .await
        .expect("create second");

    let multi_err = manager.resolve_device(None).await.err().expect("multi");
    assert!(matches!(multi_err, AppError::DeviceIdRequired));

    let explicit = manager
        .resolve_device(Some("second"))
        .await
        .expect("explicit second");
    assert_eq!(explicit.device_id(), "second");

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn duplicate_incoming_message_does_not_double_increment_unread_count() {
    let dir = test_temp_dir("unread-dedup");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), cfg, backend.clone());
    manager.boot().await.expect("boot");

    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("dupdev".to_string()),
            ..Default::default()
        })
        .await
        .expect("create dupdev");

    let chat_jid = "628100000099@s.whatsapp.net".to_string();
    let payload = MessageEventPayload {
        device_id: "dupdev".to_string(),
        device_jid: "628100000001@s.whatsapp.net".to_string(),
        timestamp: "2026-12-15T12:00:00Z".to_string(),
        id: "MSG-DUP-1".to_string(),
        chat_id: chat_jid.clone(),
        from: chat_jid.clone(),
        from_name: "Peer".to_string(),
        is_from_me: false,
        body: "hello".to_string(),
        media_type: String::new(),
        filename: String::new(),
        mime_type: String::new(),
        url: String::new(),
        direct_path: String::new(),
        media_key: None,
        file_sha256: None,
        file_enc_sha256: None,
        file_length: 0,
        context_metadata: serde_json::Value::Null,
    };

    for _ in 0..2 {
        backend
            .inject_incoming_event("dupdev", BackendEvent::Message(Box::new(payload.clone())))
            .await
            .expect("inject message");
    }

    wait_for_condition(|| {
        let pool = pool.clone();
        let chat_jid = chat_jid.clone();
        async move {
            MessageRepo::list_for_chat(&pool, "dupdev", &chat_jid, &Default::default())
                .await
                .map(|p| p.data.len() == 1)
                .unwrap_or(false)
        }
    })
    .await;

    // Allow second event to finish processing as well
    tokio::time::sleep(Duration::from_millis(50)).await;
    let chat = ChatRepo::get_optional(&pool, "dupdev", &chat_jid)
        .await
        .expect("chat query")
        .expect("chat exists");
    assert_eq!(chat.unread_count, 1);

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn remote_logged_out_event_performs_full_teardown_and_respawns_slot() {
    let dir = test_temp_dir("remote-logout");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), cfg, backend.clone());
    manager.boot().await.expect("boot");

    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("rlo1".to_string()),
            ..Default::default()
        })
        .await
        .expect("create rlo1");
    backend
        .simulate_qr_scan("rlo1", "628777000222", "RemoteLogout")
        .await
        .expect("pair rlo1");

    wait_for_condition(|| async {
        DeviceRepo::get(&pool, "rlo1")
            .await
            .map(|r| !r.jid.is_empty())
            .unwrap_or(false)
    })
    .await;

    // Seed session WAL/SHM, chat/message/contact, blast, and schedule
    let db_path = manager.session_db_path("rlo1");
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let shm_path = PathBuf::from(format!("{}-shm", db_path.display()));
    std::fs::write(&wal_path, b"wal").expect("write wal");
    std::fs::write(&shm_path, b"shm").expect("write shm");

    ContactRepo::upsert(
        &pool,
        "rlo1",
        &ContactEntry {
            jid: "628111@s.whatsapp.net".to_string(),
            name: Some("Alice".to_string()),
            push_name: None,
            phone: Some("628111".to_string()),
        },
    )
    .await
    .expect("seed contact");

    sqlx::query(
        "INSERT INTO blasts (id, device_id, account, name, message_type, asset_json, request_hash, interval_seconds, scheduled_at, status, pending, created_at, updated_at)
         VALUES ('rb1', 'rlo1', '628777000222@s.whatsapp.net', 'Blast', 'text', '{}', 'h1', 5, '2026-12-15T12:00:00Z', 'queued', 1, '2026-12-15T12:00:00Z', '2026-12-15T12:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert blast");

    sqlx::query(
        "INSERT INTO scheduled_sends (id, device_id, account, recipient, message_type, payload_json, scheduled_at, timezone, status, next_run_at, created_at, updated_at)
         VALUES ('rs1', 'rlo1', '628777000222@s.whatsapp.net', '628111@s.whatsapp.net', 'text', '{}', '2026-12-15T12:00:00Z', 'UTC', 'pending', '2026-12-15T12:00:00Z', '2026-12-15T12:00:00Z', '2026-12-15T12:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert schedule");

    // Simulate remote server-initiated LoggedOut event
    backend
        .inject_incoming_event(
            "rlo1",
            BackendEvent::DeviceLoggedOut {
                device_id: "rlo1".to_string(),
                device_jid: "628777000222@s.whatsapp.net".to_string(),
                reason: "LoggedOut".to_string(),
                timestamp: "2026-12-15T12:05:00Z".to_string(),
            },
        )
        .await
        .expect("inject remote logout");

    wait_for_condition(|| {
        let pool = pool.clone();
        let wal_path = wal_path.clone();
        let shm_path = shm_path.clone();
        async move {
            let rec_ok = DeviceRepo::get(&pool, "rlo1")
                .await
                .map(|r| r.jid.is_empty())
                .unwrap_or(false);
            let contacts_empty = ContactRepo::list_for_device(&pool, "rlo1")
                .await
                .map(|c| c.is_empty())
                .unwrap_or(false);
            rec_ok && contacts_empty && !wal_path.exists() && !shm_path.exists()
        }
    })
    .await;

    let blast_status: String = sqlx::query_scalar("SELECT status FROM blasts WHERE id = 'rb1'")
        .fetch_one(&pool)
        .await
        .expect("blast status");
    assert_eq!(blast_status, "cancelled");

    let sched_status: String =
        sqlx::query_scalar("SELECT status FROM scheduled_sends WHERE id = 'rs1'")
            .fetch_one(&pool)
            .await
            .expect("sched status");
    assert_eq!(sched_status, "cancelled");

    // Clean slot respawned -> login_qr works again
    let qr = manager.login_qr("rlo1").await.expect("re-login qr");
    assert!(qr.qr_code.starts_with("2@mock-qr-rlo1-"));

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn messaging_media_groups_contacts_and_disconnect_reconnect() {
    let dir = test_temp_dir("ops");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), cfg, backend.clone());
    manager.boot().await.expect("boot");

    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("dev1".to_string()),
            ..Default::default()
        })
        .await
        .expect("create dev1");
    backend
        .simulate_qr_scan("dev1", "6281234567890", "Sender")
        .await
        .expect("pair dev1");

    let client = manager.resolve_device(None).await.expect("resolve");
    let mock_client = backend.get_device("dev1").await.expect("mock client");

    // Disconnect & reconnect
    backend
        .simulate_disconnect("dev1", "network lost")
        .await
        .expect("disconnect");
    assert!(!manager.status("dev1").await.expect("status").is_connected);
    let reconnected = manager.reconnect_device("dev1").await.expect("reconnect");
    assert!(reconnected.is_connected);
    assert!(reconnected.is_logged_in);

    // Send text + presence
    client.send_presence(true).await.expect("presence");
    client
        .send_chat_presence("628999888777", ChatPresenceAction::Start)
        .await
        .expect("chat presence");
    let text_res = client
        .send_text(SendTextCmd {
            phone: "628999888777".to_string(),
            message: "Hello world".to_string(),
            reply_message_id: None,
            mentions: vec![],
            is_forwarded: false,
            duration_secs: None,
            message_id: Some("CUSTOM-TEXT-1".to_string()),
        })
        .await
        .expect("send_text");
    assert_eq!(text_res.chat_jid, "628999888777@s.whatsapp.net");
    assert_eq!(text_res.message_id, "CUSTOM-TEXT-1");

    // Send media & download media round-trip + reused_upload
    let payload_bytes = Bytes::from_static(b"\x89PNG\r\n\x1a\nmock-image-bytes");
    let media_res = client
        .send_media(SendMediaCmd {
            phone: "628999888777".to_string(),
            kind: MediaKind::Image,
            data: payload_bytes.clone(),
            mime_type: "image/png".to_string(),
            filename: Some("photo.png".to_string()),
            caption: Some("Look!".to_string()),
            view_once: false,
            ptt: false,
            compress: false,
            duration_secs: None,
            media_duration_secs: None,
            reused_upload: None,
            is_forwarded: false,
            reply_message_id: None,
            message_id: None,
        })
        .await
        .expect("send_media");
    let uploaded_meta = media_res.media.clone().expect("media upload metadata");
    assert!(!uploaded_meta.url.is_empty());
    assert!(!uploaded_meta.direct_path.is_empty());

    let reused_res = client
        .send_media(SendMediaCmd {
            phone: "628999888777".to_string(),
            kind: MediaKind::Image,
            data: Bytes::new(),
            mime_type: "image/png".to_string(),
            filename: Some("photo.png".to_string()),
            caption: Some("Forwarded!".to_string()),
            view_once: false,
            ptt: false,
            compress: false,
            duration_secs: None,
            media_duration_secs: None,
            reused_upload: Some(uploaded_meta.clone()),
            is_forwarded: true,
            reply_message_id: None,
            message_id: Some("REUSED-1".to_string()),
        })
        .await
        .expect("send_media reused_upload");
    assert_eq!(reused_res.message_id, "REUSED-1");
    assert_eq!(
        reused_res.media.as_ref().map(|m| m.direct_path.as_str()),
        Some(uploaded_meta.direct_path.as_str())
    );

    let downloaded = client
        .download_media(MediaDownloadRef {
            chat_jid: media_res.chat_jid.clone(),
            message_id: media_res.message_id.clone(),
            media_type: "image".to_string(),
            url: String::new(),
            direct_path: String::new(),
            media_key: None,
            file_sha256: None,
            file_enc_sha256: None,
            file_length: payload_bytes.len() as u64,
            filename: "photo.png".to_string(),
            mime_type: "image/png".to_string(),
        })
        .await
        .expect("download_media");
    assert_eq!(downloaded.data, payload_bytes);
    assert_eq!(downloaded.mime_type, "image/png");

    // Message actions: react, update/edit, star, pin, set_chat_read, forwarded send, revoke, delete
    let target_ctx = MessageTargetContext {
        from_me: true,
        participant: None,
    };
    client
        .react_message(&text_res.chat_jid, &text_res.message_id, "👍", target_ctx.clone())
        .await
        .expect("react");
    client
        .update_message(&text_res.chat_jid, &text_res.message_id, "Hello edited")
        .await
        .expect("edit");
    client
        .star_message(&text_res.chat_jid, &text_res.message_id, true, target_ctx.clone())
        .await
        .expect("star");
    client
        .pin_message(
            &text_res.chat_jid,
            &text_res.message_id,
            true,
            Some(86400),
            target_ctx.clone(),
        )
        .await
        .expect("pin");
    client
        .set_chat_read(&text_res.chat_jid, false)
        .await
        .expect("set_chat_read");
    assert_eq!(mock_client.chat_read_state(&text_res.chat_jid).await, Some(false));
    client
        .send_text(SendTextCmd {
            phone: "628555444333@s.whatsapp.net".to_string(),
            message: "Forwarded hello".to_string(),
            reply_message_id: None,
            mentions: vec![],
            is_forwarded: true,
            duration_secs: None,
            message_id: None,
        })
        .await
        .expect("forward");
    client
        .revoke_message(&text_res.chat_jid, &text_res.message_id, target_ctx.clone())
        .await
        .expect("revoke");
    client
        .delete_message(&media_res.chat_jid, &media_res.message_id, target_ctx)
        .await
        .expect("delete");

    // Contacts, blocklist, check_phones, avatar, business profile
    mock_client
        .seed_contact(ContactEntry {
            jid: "628999888777@s.whatsapp.net".to_string(),
            name: Some("Charlie".to_string()),
            push_name: Some("Chaz".to_string()),
            phone: Some("628999888777".to_string()),
        })
        .await;
    mock_client
        .seed_avatar(
            "628999888777",
            Some(AvatarResult {
                url: "https://example.com/a.jpg".to_string(),
                id: "av1".to_string(),
                avatar_type: "image".to_string(),
            }),
            false,
        )
        .await;
    mock_client
        .seed_business_profile(BusinessProfileResult {
            jid: "628999888777@s.whatsapp.net".to_string(),
            description: Some("Bakery".to_string()),
            category: Some("Food".to_string()),
            email: None,
            website: None,
            address: None,
        })
        .await;
    assert_eq!(client.list_contacts().await.expect("contacts").len(), 1);
    assert_eq!(
        client
            .user_avatar("628999888777", false, false)
            .await
            .expect("avatar")
            .id,
        "av1"
    );
    assert_eq!(
        client
            .business_profile("628999888777")
            .await
            .expect("biz")
            .category.as_deref(),
        Some("Food")
    );
    client
        .set_block("628999888777", true)
        .await
        .expect("block");
    assert_eq!(client.list_blocklist().await.expect("blocklist").len(), 1);
    let checks = client
        .check_phones(vec!["628999888777".to_string()])
        .await
        .expect("check_phones");
    assert!(checks[0].is_on_whatsapp);

    // Group CRUD + participant requests + invite link
    let group = client
        .create_group("Rust Devs", vec!["628333333333".to_string()])
        .await
        .expect("create_group");
    assert!(group.jid.ends_with("@g.us"));
    client
        .set_group_name(&group.jid, "Rustacean Club")
        .await
        .expect("set_group_name");
    client
        .set_group_topic(&group.jid, "Async Rust")
        .await
        .expect("set_group_topic");
    client
        .set_group_locked(&group.jid, true)
        .await
        .expect("set_group_locked");
    client
        .set_group_announce(&group.jid, true)
        .await
        .expect("set_group_announce");
    let link = client
        .group_invite_link(&group.jid, false)
        .await
        .expect("invite_link");
    let fetched = client
        .group_info_from_link(&link)
        .await
        .expect("group_info_from_link");
    assert_eq!(fetched.name, "Rustacean Club");
    assert!(fetched.is_locked);
    assert!(fetched.is_announce);

    let add_out = client
        .update_group_participants(
            &group.jid,
            vec!["628444444444".to_string()],
            ParticipantAction::Add,
        )
        .await
        .expect("add participant");
    assert_eq!(add_out[0].status, "200");

    mock_client
        .seed_join_request(
            &group.jid,
            JoinRequestEntry {
                jid: "628555555555@s.whatsapp.net".to_string(),
                requested_at: "2026-12-15T12:00:00Z".to_string(),
            },
        )
        .await;
    let reqs = client
        .group_participant_requests(&group.jid)
        .await
        .expect("join reqs");
    assert_eq!(reqs.len(), 1);
    client
        .resolve_group_requests(&group.jid, vec!["628555555555".to_string()], true)
        .await
        .expect("approve req");

    client.leave_group(&group.jid).await.expect("leave");
    assert!(
        client
            .list_joined_groups(false)
            .await
            .expect("groups")
            .is_empty()
    );

    // Newsletters
    mock_client
        .seed_newsletter(
            NewsletterInfoResult {
                jid: "120363000000000001@newsletter".to_string(),
                name: "Updates".to_string(),
                description: None,
                subscriber_count: 42,
                verification: Some("verified".to_string()),
                invite_code: Some("nl-code".to_string()),
                state: Some("active".to_string()),
                role: Some("subscriber".to_string()),
            },
            true,
            vec![NewsletterMessageResult {
                server_id: 1,
                timestamp: "2026-12-15T12:00:00Z".to_string(),
                views: 100,
                message_type: "text".to_string(),
                reactions_count: 0,
                text: Some("Release v1".to_string()),
            }],
        )
        .await;
    assert_eq!(client.list_newsletters().await.expect("nls").len(), 1);
    assert_eq!(
        client
            .newsletter_messages("120363000000000001@newsletter", 10, None)
            .await
            .expect("nl msgs")
            .len(),
        1
    );

    let sent = backend.sent_messages("dev1").await;
    assert!(sent.len() >= 3);

    // Seed dummy media check
    mock_client
        .seed_media(
            "x@s.whatsapp.net",
            "m1",
            DownloadedMedia {
                data: Bytes::from_static(b"ok"),
                mime_type: "text/plain".to_string(),
                filename: "ok.txt".to_string(),
                media_type: "document".to_string(),
            },
        )
        .await;

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn incoming_events_persist_to_sqlite_and_fanout_to_subscribers() {
    let dir = test_temp_dir("events");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), cfg, backend.clone());
    manager.boot().await.expect("boot");

    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("evdev".to_string()),
            ..Default::default()
        })
        .await
        .expect("create evdev");

    let mut sub = manager.subscribe_events();

    backend
        .simulate_qr_scan("evdev", "628100000001", "Receiver")
        .await
        .expect("pair");

    let chat_jid = "628100000002@s.whatsapp.net".to_string();
    let msg_id = "INCOMING-1".to_string();

    backend
        .inject_incoming_event(
            "evdev",
            BackendEvent::Message(Box::new(MessageEventPayload {
                device_id: "evdev".to_string(),
                device_jid: "628100000001@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:00:00Z".to_string(),
                id: msg_id.clone(),
                chat_id: chat_jid.clone(),
                from: chat_jid.clone(),
                from_name: "Peer".to_string(),
                is_from_me: false,
                body: "initial text".to_string(),
                media_type: String::new(),
                filename: String::new(),
                mime_type: String::new(),
                url: String::new(),
                direct_path: String::new(),
                media_key: None,
                file_sha256: None,
                file_enc_sha256: None,
                file_length: 0,
                context_metadata: serde_json::json!({"reply_message_id": "PREV-0"}),
            })),
        )
        .await
        .expect("inject message");

    backend
        .inject_incoming_event(
            "evdev",
            BackendEvent::MessageReaction {
                device_id: "evdev".to_string(),
                device_jid: "628100000001@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:01:00Z".to_string(),
                message_id: msg_id.clone(),
                chat_id: chat_jid.clone(),
                from: chat_jid.clone(),
                emoji: "❤️".to_string(),
                is_from_me: false,
            },
        )
        .await
        .expect("inject reaction");

    backend
        .inject_incoming_event(
            "evdev",
            BackendEvent::MessageEdited {
                device_id: "evdev".to_string(),
                device_jid: "628100000001@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:02:00Z".to_string(),
                original_message_id: msg_id.clone(),
                edit_event_id: "EDIT-1".to_string(),
                chat_id: chat_jid.clone(),
                from: chat_jid.clone(),
                new_body: "edited text".to_string(),
            },
        )
        .await
        .expect("inject edit");

    // Verify central broadcast subscriber receives events
    let mut saw_message = false;
    let mut saw_edit = false;
    for _ in 0..10 {
        let Ok(ev) = tokio::time::timeout(Duration::from_secs(1), sub.recv()).await else {
            break;
        };
        match ev.expect("recv") {
            BackendEvent::Message(p) if p.id == msg_id => saw_message = true,
            BackendEvent::MessageEdited {
                original_message_id, ..
            } if original_message_id == msg_id => saw_edit = true,
            _ => {}
        }
        if saw_message && saw_edit {
            break;
        }
    }
    assert!(saw_message && saw_edit);

    // Wait for SQLite persistence of message, reaction, and edit
    wait_for_condition(|| {
        let pool = pool.clone();
        let chat_jid = chat_jid.clone();
        let msg_id = msg_id.clone();
        async move {
            let Ok(page) =
                MessageRepo::list_for_chat(&pool, "evdev", &chat_jid, &Default::default()).await
            else {
                return false;
            };
            page.data
                .iter()
                .find(|m| m.id == msg_id)
                .is_some_and(|m| m.reactions.len() == 1 && m.edits.len() == 1)
        }
    })
    .await;

    let page = MessageRepo::list_for_chat(&pool, "evdev", &chat_jid, &Default::default())
        .await
        .expect("list_for_chat");
    let detail = page.data.into_iter().find(|m| m.id == msg_id).expect("msg");
    assert_eq!(detail.content, "edited text");
    assert_eq!(detail.reactions[0].emoji, "❤️");
    assert_eq!(detail.edits[0].new_content, "edited text");

    // Inject MessageRevoked -> marks is_revoked
    backend
        .inject_incoming_event(
            "evdev",
            BackendEvent::MessageRevoked {
                device_id: "evdev".to_string(),
                device_jid: "628100000001@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:03:00Z".to_string(),
                message_id: msg_id.clone(),
                chat_id: chat_jid.clone(),
                from: chat_jid.clone(),
                is_from_me: false,
            },
        )
        .await
        .expect("inject revoke");

    wait_for_condition(|| {
        let pool = pool.clone();
        let chat_jid = chat_jid.clone();
        let msg_id = msg_id.clone();
        async move {
            MessageRepo::list_for_chat(&pool, "evdev", &chat_jid, &Default::default())
                .await
                .map(|p| p.data.iter().any(|m| m.id == msg_id && m.is_revoked))
                .unwrap_or(false)
        }
    })
    .await;

    // Inject MessageDeleted -> removes message row
    backend
        .inject_incoming_event(
            "evdev",
            BackendEvent::MessageDeleted {
                device_id: "evdev".to_string(),
                device_jid: "628100000001@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:04:00Z".to_string(),
                message_id: msg_id.clone(),
                chat_id: chat_jid.clone(),
            },
        )
        .await
        .expect("inject delete");

    wait_for_condition(|| {
        let pool = pool.clone();
        let chat_jid = chat_jid.clone();
        async move {
            MessageRepo::list_for_chat(&pool, "evdev", &chat_jid, &Default::default())
                .await
                .map(|p| p.data.is_empty())
                .unwrap_or(false)
        }
    })
    .await;

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn ordered_logout_and_delete_teardown_cancels_jobs_and_removes_session_files() {
    let dir = test_temp_dir("teardown");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), cfg, backend.clone());
    manager.boot().await.expect("boot");

    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("td1".to_string()),
            ..Default::default()
        })
        .await
        .expect("create td1");
    backend
        .simulate_qr_scan("td1", "628777000111", "Teardown")
        .await
        .expect("pair td1");

    wait_for_condition(|| async {
        DeviceRepo::get(&pool, "td1")
            .await
            .map(|r| !r.jid.is_empty())
            .unwrap_or(false)
    })
    .await;

    // Create WAL and SHM siblings alongside session `.db` to verify full `.db*` cleanup
    let db_path = manager.session_db_path("td1");
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let shm_path = PathBuf::from(format!("{}-shm", db_path.display()));
    std::fs::write(&wal_path, b"wal").expect("write wal");
    std::fs::write(&shm_path, b"shm").expect("write shm");
    assert!(db_path.exists() && wal_path.exists() && shm_path.exists());

    // Insert pending blast and scheduled_send for td1
    sqlx::query(
        "INSERT INTO blasts (id, device_id, account, name, message_type, asset_json, request_hash, interval_seconds, scheduled_at, status, pending, created_at, updated_at)
         VALUES ('b1', 'td1', '628777000111@s.whatsapp.net', 'Test Blast', 'text', '{}', 'hash1', 5, '2026-12-15T12:00:00Z', 'queued', 1, '2026-12-15T12:00:00Z', '2026-12-15T12:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert blast");

    sqlx::query(
        "INSERT INTO scheduled_sends (id, device_id, account, recipient, message_type, payload_json, scheduled_at, timezone, status, next_run_at, created_at, updated_at)
         VALUES ('s1', 'td1', '628777000111@s.whatsapp.net', '628111@s.whatsapp.net', 'text', '{}', '2026-12-15T12:00:00Z', 'UTC', 'pending', '2026-12-15T12:00:00Z', '2026-12-15T12:00:00Z', '2026-12-15T12:00:00Z')",
    )
    .execute(&pool)
    .await
    .expect("insert schedule");

    // 1. Logout teardown: cancels blasts & schedules, clears identity, removes old WAL/SHM, respawns fresh slot
    manager.logout_device("td1").await.expect("logout_device");

    let blast_status: String = sqlx::query_scalar("SELECT status FROM blasts WHERE id = 'b1'")
        .fetch_one(&pool)
        .await
        .expect("blast status");
    assert_eq!(blast_status, "cancelled");

    let sched_status: String =
        sqlx::query_scalar("SELECT status FROM scheduled_sends WHERE id = 's1'")
            .fetch_one(&pool)
            .await
            .expect("sched status");
    assert_eq!(sched_status, "cancelled");

    assert!(!wal_path.exists());
    assert!(!shm_path.exists());

    let rec = DeviceRepo::get(&pool, "td1").await.expect("td1 record");
    assert!(rec.jid.is_empty());

    // Fresh unauthenticated slot can start a new QR login
    let new_qr = manager.login_qr("td1").await.expect("re-login qr");
    assert!(new_qr.qr_code.starts_with("2@mock-qr-td1-"));

    // 2. Delete teardown: removes `.db*` files completely and removes `devices` row
    std::fs::write(&wal_path, b"wal2").expect("write wal2");
    std::fs::write(&shm_path, b"shm2").expect("write shm2");

    manager.delete_device("td1").await.expect("delete_device");

    assert!(!db_path.exists());
    assert!(!wal_path.exists());
    assert!(!shm_path.exists());

    let after = manager.get_device("td1").await;
    assert!(matches!(after, Err(AppError::DeviceNotFound(_))));

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stale_logged_out_from_old_slot_does_not_tear_down_respawned_or_recreated_slot() {
    let dir = test_temp_dir("logout-slot-race");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = test_config(dir.clone(), true);
    let backend = Arc::new(MockWhatsAppBackend::new());
    let manager = DeviceManager::new(pool.clone(), cfg, backend.clone());
    manager.boot().await.expect("boot");

    // 1. Create & pair initial slot
    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("race-dev".to_string()),
            ..Default::default()
        })
        .await
        .expect("create race-dev");
    backend
        .simulate_qr_scan("race-dev", "628111000111", "InitialUser")
        .await
        .expect("pair initial");
    wait_for_condition(|| async {
        DeviceRepo::get(&pool, "race-dev")
            .await
            .map(|r| !r.jid.is_empty())
            .unwrap_or(false)
    })
    .await;

    // 2. Call logout_device (which triggers old_client.logout() -> emits DeviceLoggedOut)
    //    and immediately start login_qr on the respawned slot.
    for round in 0..5 {
        manager
            .logout_device("race-dev")
            .await
            .expect("logout_device");
        let fresh_client = backend.get_device("race-dev").await.expect("fresh client");
        let qr = manager
            .login_qr("race-dev")
            .await
            .expect("immediate login_qr after logout");
        assert!(qr.qr_code.starts_with("2@mock-qr-race-dev-"));

        // Write a sentinel sibling file to detect any spurious remove_session_sqlite_files run
        let db_path = manager.session_db_path("race-dev");
        let wal_sentinel = PathBuf::from(format!("{}-wal", db_path.display()));
        std::fs::write(&wal_sentinel, format!("keep-{round}")).expect("write wal sentinel");

        // Yield & wait so any delayed remote_logout_rx message would have executed
        tokio::time::sleep(Duration::from_millis(40)).await;

        let after_client = backend
            .get_device("race-dev")
            .await
            .expect("client still registered");
        assert!(
            Arc::ptr_eq(&fresh_client, &after_client),
            "stale DeviceLoggedOut tore down respawned slot on round {round}"
        );
        assert!(
            wal_sentinel.exists(),
            "stale DeviceLoggedOut deleted fresh session files on round {round}"
        );
    }

    // 3. Also verify delete_device + immediate create_device + login_qr with same device_id
    manager
        .delete_device("race-dev")
        .await
        .expect("delete_device");
    manager
        .create_device(CreateDeviceRequest {
            device_id: Some("race-dev".to_string()),
            ..Default::default()
        })
        .await
        .expect("recreate race-dev");
    let recreated_client = backend
        .get_device("race-dev")
        .await
        .expect("recreated client");
    let qr = manager
        .login_qr("race-dev")
        .await
        .expect("login_qr on recreated device");
    assert!(qr.qr_code.starts_with("2@mock-qr-race-dev-"));

    tokio::time::sleep(Duration::from_millis(50)).await;

    let current_client = backend
        .get_device("race-dev")
        .await
        .expect("client after delay");
    assert!(Arc::ptr_eq(&recreated_client, &current_client));

    // Re-pairing the recreated device succeeds cleanly
    backend
        .simulate_qr_scan("race-dev", "628222000222", "RecreatedUser")
        .await
        .expect("pair recreated");
    wait_for_condition(|| async {
        DeviceRepo::get(&pool, "race-dev")
            .await
            .map(|r| r.jid == "628222000222@s.whatsapp.net")
            .unwrap_or(false)
    })
    .await;

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}
