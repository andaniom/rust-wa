use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::routing::get;
use chrono::{Duration as ChronoDuration, SecondsFormat, Utc};
use rust_wa_core::config::Config;
use rust_wa_core::db::blasts::BlastRepo;
use rust_wa_core::db::create_in_memory_pool;
use rust_wa_core::db::devices::DeviceRepo;
use rust_wa_core::db::messages::MessageRepo;
use rust_wa_core::domain::{
    BlastListFilter, BlastMessageType, CreateBlastInput, CreateDeviceRequest,
};
use rust_wa_core::error::AppError;
use rust_wa_whatsapp::{DeviceManager, MockDeviceClient, MockWhatsAppBackend};
use rust_wa_workers::{
    BlastAsset, BlastWorker, BlastWorkerConfig, compute_blast_cooldown_duration,
    compute_device_sender_ref, device_account_key, parse_and_render_blast_csv,
    validate_utf8_no_nul, verify_sender_ref,
};
use tokio::net::TcpListener;

#[test]
fn csv_validation_template_rendering_and_deduplication() {
    // Reject NUL bytes
    assert!(matches!(
        validate_utf8_no_nul(b"phone,name\n628111,A\0B"),
        Err(AppError::InvalidRequest(_))
    ));
    // Reject invalid UTF-8
    assert!(matches!(
        validate_utf8_no_nul(&[0xff, 0xfe, 0x00]),
        Err(AppError::InvalidRequest(_))
    ));
    // Reject missing phone column
    assert!(matches!(
        parse_and_render_blast_csv(b"name,code\nAlice,123\n", "Hi {{name}}"),
        Err(AppError::InvalidRequest(_))
    ));
    // Reject missing template variable
    assert!(matches!(
        parse_and_render_blast_csv(b"phone,name\n62811111,Alice\n", "Hi {{missing}}"),
        Err(AppError::InvalidRequest(_))
    ));
    // Reject unclosed placeholder
    assert!(matches!(
        parse_and_render_blast_csv(b"phone,name\n62811111,Alice\n", "Hi {{name"),
        Err(AppError::InvalidRequest(_))
    ));

    // Case-insensitive PHONE column + deduplication on normalized resolved_jid
    let csv = b"\xef\xbb\xbfPHONE,name,code\n+628123456789,Alice,A1\n628123456789,Alice Dup,A2\n628987654321,Bob,B1\n";
    let parsed = parse_and_render_blast_csv(csv, "Hello {{name}}! Code={{code}}").unwrap();
    assert_eq!(parsed.total_recipients, 2);
    assert_eq!(parsed.skipped_duplicates, 1);
    assert_eq!(parsed.recipients[0].row_num, 1);
    assert_eq!(
        parsed.recipients[0].resolved_jid,
        "628123456789@s.whatsapp.net"
    );
    assert_eq!(parsed.recipients[0].message, "Hello Alice! Code=A1");
    assert_eq!(parsed.recipients[1].row_num, 3);
    assert_eq!(parsed.recipients[1].message, "Hello Bob! Code=B1");
}

#[tokio::test]
async fn sender_ref_verification_matches_and_rejects_mismatch() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-blast-ref-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg, backend);

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("dev1".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();

    let rec = DeviceRepo::get(&pool, "dev1").await.unwrap();
    let sender_ref = compute_device_sender_ref(&rec, Some("628111000@s.whatsapp.net"));
    verify_sender_ref(&sender_ref, &sender_ref).unwrap();
    assert!(verify_sender_ref(&sender_ref, "wrong-ref").is_err());
    assert!(verify_sender_ref(&sender_ref, "").is_err());

    let _ = std::fs::remove_dir_all(&storage_dir);
}

#[tokio::test]
async fn blast_sequential_dispatch_cooldown_pause_resume_cancel() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-blast-test-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let mock_backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), mock_backend.clone());

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("dev-a".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();

    // Pair device via MockWhatsAppBackend handle
    let mock_client: Arc<MockDeviceClient> = mock_backend.get_device("dev-a").await.unwrap();
    mock_client
        .simulate_qr_scan("628111000111@s.whatsapp.net", "Blast Sender")
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let dev_rec = DeviceRepo::get(&pool, "dev-a").await.unwrap();
    assert_eq!(dev_rec.jid, "628111000111@s.whatsapp.net");
    let account = device_account_key(&dev_rec.device_id, &dev_rec.jid);
    let sender_ref = compute_device_sender_ref(&dev_rec, Some(&dev_rec.jid));
    verify_sender_ref(&sender_ref, &mgr.get_device("dev-a").await.unwrap().sender_ref.unwrap())
        .unwrap();

    let csv = b"phone,name\n628100000001,Alice\n628100000002,Bob\n628100000003,Carol\n";
    let parsed = parse_and_render_blast_csv(csv, "Hi {{name}}").unwrap();

    let blast = BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-1".to_string(),
            device_id: "dev-a".to_string(),
            account: account.clone(),
            name: "Promo".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "hash-1".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: parsed.recipients,
        },
    )
    .await
    .unwrap();
    assert_eq!(blast.pending, 3);

    let worker = BlastWorker::with_config(
        pool.clone(),
        cfg,
        mgr.clone(),
        BlastWorkerConfig {
            poll_interval: std::time::Duration::from_millis(50),
            enable_jitter: false,
        },
    );

    // Step 1: dispatches first recipient and sets cooldown >= 2s
    assert!(worker.step().await.unwrap());
    let after1 = BlastRepo::get(&pool, "dev-a", "blast-1").await.unwrap();
    assert_eq!(after1.sent, 1);
    assert_eq!(after1.pending, 2);
    assert_eq!(after1.status, "running");
    assert_eq!(mock_client.sent_messages().await.len(), 1);

    // Step 2 immediately: blocked by cooldown
    assert!(!worker.step().await.unwrap());

    // Pause -> Resume -> Cancel
    let paused = worker.pause("dev-a", "blast-1").await.unwrap();
    assert_eq!(paused.status, "paused");

    let resumed = worker.resume("dev-a", "blast-1").await.unwrap();
    assert_eq!(resumed.status, "queued");

    let cancelled = worker.cancel("dev-a", "blast-1").await.unwrap();
    assert_eq!(cancelled.status, "cancelled");
    assert_eq!(cancelled.sent, 1);
    assert_eq!(cancelled.cancelled, 2);
    assert_eq!(cancelled.pending, 0);

    let recips = BlastRepo::list_recipients(&pool, "dev-a", "blast-1", &BlastListFilter::default())
        .await
        .unwrap();
    assert_eq!(recips.data[0].status, "sent");
    assert_eq!(recips.data[1].status, "cancelled");
    assert_eq!(recips.data[2].status, "cancelled");

    let _ = std::fs::remove_dir_all(&storage_dir);
}

#[tokio::test]
async fn blast_startup_recovery_and_single_flight_per_account() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-blast-rec-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let mock_backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), mock_backend.clone());

    for id in ["slot-1", "slot-2"] {
        mgr.create_device(CreateDeviceRequest {
            device_id: Some(id.to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
        let mc = mock_backend.get_device(id).await.unwrap();
        mc.simulate_qr_scan("628222333444@s.whatsapp.net", "Shared Acc")
            .await
            .unwrap();
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let csv1 = parse_and_render_blast_csv(b"phone\n628100001\n628100002\n", "msg1").unwrap();
    let csv2 = parse_and_render_blast_csv(b"phone\n628100003\n", "msg2").unwrap();

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "b1".to_string(),
            device_id: "slot-1".to_string(),
            account: "628222333444@s.whatsapp.net".to_string(),
            name: "B1".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h1".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: csv1.recipients,
        },
    )
    .await
    .unwrap();

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "b2".to_string(),
            device_id: "slot-2".to_string(),
            account: "628222333444@s.whatsapp.net".to_string(),
            name: "B2".to_string(),
            message_type: BlastMessageType::Text,
            asset_json: "{}".to_string(),
            request_hash: "h2".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-02T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: csv2.recipients,
        },
    )
    .await
    .unwrap();

    // Claim b1 row 1 -> now sending = 1 for shared account
    let now = (Utc::now() + ChronoDuration::seconds(1)).to_rfc3339_opts(SecondsFormat::Secs, true);
    let claimed = BlastRepo::claim_next_due(&pool, &now).await.unwrap().unwrap();
    assert_eq!(claimed.blast.id, "b1");

    // Second claim must return None due to per-account single-flight lock!
    assert!(BlastRepo::claim_next_due(&pool, &now).await.unwrap().is_none());

    // Startup recovery must move interrupted `sending` -> `unknown`
    let worker = BlastWorker::new(pool.clone(), cfg, mgr);
    let recovered = worker.recover_on_startup().await.unwrap();
    assert_eq!(recovered, 1);

    let b1 = BlastRepo::get(&pool, "slot-1", "b1").await.unwrap();
    assert_eq!(b1.sending, 0);
    assert_eq!(b1.unknown, 1);
    assert_eq!(b1.pending, 1);
    assert_eq!(b1.status, "running");

    // Now b1's remaining pending recipient can proceed!
    assert!(worker.step().await.unwrap());
    let b1_after = BlastRepo::get(&pool, "slot-1", "b1").await.unwrap();
    assert_eq!(b1_after.sent, 1);
    assert_eq!(b1_after.unknown, 1);
    assert_eq!(b1_after.pending, 0);
    assert_eq!(b1_after.status, "completed");

    let _ = std::fs::remove_dir_all(&storage_dir);
}

#[test]
fn blast_cooldown_bounds() {
    for interval in [1, 2, 10, 60, 120] {
        let clamped = interval.clamp(2, 60) as u64;
        let d = compute_blast_cooldown_duration(interval, true);
        let max_jitter = (clamped * 1000 / 4).min(2000);
        assert!(d.as_millis() >= (clamped * 1000) as u128);
        assert!(d.as_millis() <= (clamped * 1000 + max_jitter) as u128);
    }
}

#[tokio::test]
async fn blast_media_url_single_fetch_cached_across_recipients_and_persists_media_metadata() {
    let fetch_hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&fetch_hits);
    let payload_bytes = b"mock-jpeg-payload-12345".to_vec();
    let payload_clone = payload_bytes.clone();

    let app = Router::new().route(
        "/promo.jpg",
        get(move || {
            let hits = Arc::clone(&hits_clone);
            let body = payload_clone.clone();
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                body
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server_handle = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });

    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-blast-cache-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        allow_private_urls: true,
        ..Config::default()
    });
    let mock_backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), mock_backend.clone());

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("cache-dev".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let mock_client = mock_backend.get_device("cache-dev").await.unwrap();
    mock_client
        .simulate_qr_scan("628111000999@s.whatsapp.net", "Cache Sender")
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let csv = b"phone,name\n628100000011,Alice\n628100000012,Bob\n628100000013,Carol\n";
    let parsed = parse_and_render_blast_csv(csv, "Promo for {{name}}").unwrap();

    let asset = BlastAsset {
        data_base64: None,
        media_url: Some(format!("http://{addr}/promo.jpg")),
        mime_type: "image/jpeg".to_string(),
        filename: Some("promo.jpg".to_string()),
    };

    BlastRepo::create(
        &pool,
        CreateBlastInput {
            id: "blast-media-cache".to_string(),
            device_id: "cache-dev".to_string(),
            account: "628111000999@s.whatsapp.net".to_string(),
            name: "Cached Media Blast".to_string(),
            message_type: BlastMessageType::Image,
            asset_json: serde_json::to_string(&asset).unwrap(),
            request_hash: "hash-media-cache".to_string(),
            interval_seconds: 2,
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
            recipients: parsed.recipients,
        },
    )
    .await
    .unwrap();

    let worker = BlastWorker::with_config(
        pool.clone(),
        cfg,
        mgr,
        BlastWorkerConfig {
            poll_interval: std::time::Duration::from_millis(50),
            enable_jitter: false,
        },
    );

    for i in 0..3 {
        assert!(worker.step().await.unwrap(), "step {i} failed");
        sqlx::query("DELETE FROM blast_cooldowns")
            .execute(&pool)
            .await
            .unwrap();
    }

    assert!(!worker.step().await.unwrap());

    let final_blast = BlastRepo::get(&pool, "cache-dev", "blast-media-cache")
        .await
        .unwrap();
    assert_eq!(final_blast.status, "completed");
    assert_eq!(final_blast.sent, 3);
    assert_eq!(final_blast.pending, 0);

    // Media URL must have been fetched only once for all 3 recipients!
    assert_eq!(fetch_hits.load(Ordering::SeqCst), 1);

    let sent_msgs = mock_client.sent_messages().await;
    assert_eq!(sent_msgs.len(), 3);
    for msg in &sent_msgs {
        assert_eq!(msg.media_bytes.as_deref(), Some(payload_bytes.as_slice()));
        let persisted = MessageRepo::get(&pool, "cache-dev", &msg.message_id, Some(&msg.chat_jid))
            .await
            .unwrap();
        assert_eq!(persisted.media_type, "image");
        assert_eq!(persisted.filename, "promo.jpg");
        assert_eq!(persisted.file_length, payload_bytes.len() as i64);
        assert!(persisted.url.contains("https://mmg.whatsapp.net/mock/"));
        assert!(persisted.direct_path.contains("/v/mock/"));
        assert!(persisted.media_key.is_some());
        assert!(persisted.file_sha256.is_some());
        assert!(persisted.file_enc_sha256.is_some());
    }

    server_handle.abort();
    let _ = std::fs::remove_dir_all(&storage_dir);
}
