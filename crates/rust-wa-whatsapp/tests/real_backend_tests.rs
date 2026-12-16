use std::path::PathBuf;
use std::sync::Arc;

use rust_wa_core::config::Config;
use rust_wa_core::db::contacts::ContactRepo;
use rust_wa_core::db::devices::DeviceRepo;
use rust_wa_core::db::pool::create_in_memory_pool;
use rust_wa_core::domain::{ContactEntry, CreateDeviceRequest, SendTextCmd};
use rust_wa_core::error::AppError;
use rust_wa_core::traits::WhatsAppBackend;
use rust_wa_whatsapp::{DeviceManager, WhatsAppRustBackend};
use tokio::sync::broadcast;
use uuid::Uuid;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rust-wa-real-test-{label}-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

#[tokio::test]
async fn real_backend_creates_sqlite_store_and_rejects_unpaired_reconnect_and_sends() {
    let dir = temp_dir("unpaired");
    let pool = create_in_memory_pool().await.expect("pool");
    let backend = WhatsAppRustBackend::with_options(Some(pool), 2 * 1024 * 1024, false);
    let session_path = dir.join("sessions").join("real-dev-1.db");
    let (tx, _rx) = broadcast::channel(64);

    let client = backend
        .create_device_client("real-dev-1", &session_path, tx)
        .await
        .expect("create_device_client");

    assert_eq!(client.device_id(), "real-dev-1");
    assert!(session_path.exists(), "SqliteStore file should be created");

    let st = client.status().await;
    assert!(!st.is_connected);
    assert!(!st.is_logged_in);
    assert!(st.jid.is_empty());

    let reconnect_err = client
        .reconnect()
        .await
        .expect_err("unpaired reconnect must fail");
    assert!(matches!(reconnect_err, AppError::DeviceNotLoggedIn(ref id) if id == "real-dev-1"));

    let send_err = client
        .send_text(SendTextCmd {
            phone: "628111111111".to_string(),
            message: "hi".to_string(),
            reply_message_id: None,
            mentions: vec![],
            is_forwarded: false,
            duration_secs: None,
            message_id: None,
        })
        .await
        .expect_err("unpaired send must fail");
    assert!(matches!(send_err, AppError::DeviceNotLoggedIn(_)));

    let list_contacts_err = client
        .list_contacts()
        .await
        .expect_err("unpaired list_contacts must fail");
    assert!(matches!(list_contacts_err, AppError::DeviceNotLoggedIn(_)));

    let chat_read_err = client
        .set_chat_read("628111111111@s.whatsapp.net", true)
        .await
        .expect_err("unpaired set_chat_read must fail");
    assert!(matches!(chat_read_err, AppError::DeviceNotLoggedIn(_)));

    client.shutdown().await.expect("shutdown");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn real_backend_with_device_manager_lifecycle_and_sqlite_cleanup() {
    let dir = temp_dir("mgr-lifecycle");
    let pool = create_in_memory_pool().await.expect("pool");
    let cfg = Arc::new(Config {
        storage_dir: dir.clone(),
        max_file_size: 4 * 1024 * 1024,
        allow_private_urls: false,
        ..Config::default()
    });
    let backend = Arc::new(WhatsAppRustBackend::with_options(
        Some(pool.clone()),
        cfg.max_file_size,
        cfg.allow_private_urls,
    ));
    let manager = DeviceManager::new(pool.clone(), cfg, backend);
    manager.boot().await.expect("boot");

    let created = manager
        .create_device(CreateDeviceRequest {
            device_id: Some("real-mgr-1".to_string()),
            display_name: Some("Real Device".to_string()),
            ..Default::default()
        })
        .await
        .expect("create_device");
    assert_eq!(created.device_id, "real-mgr-1");
    assert!(!created.is_logged_in);

    let db_path = manager.session_db_path("real-mgr-1");
    assert!(db_path.exists());

    // Pre-seed a contact and verify logout_device clears session data and removes .db* files
    ContactRepo::upsert(
        &pool,
        "real-mgr-1",
        &ContactEntry {
            jid: "628123456@s.whatsapp.net".to_string(),
            name: Some("Saved Contact".to_string()),
            push_name: None,
            phone: Some("628123456".to_string()),
        },
    )
    .await
    .expect("seed contact");

    manager
        .logout_device("real-mgr-1")
        .await
        .expect("logout_device");
    assert!(
        ContactRepo::list_for_device(&pool, "real-mgr-1")
            .await
            .expect("contacts")
            .is_empty()
    );
    assert!(
        db_path.exists(),
        "respawned clean slot recreates fresh SqliteStore"
    );

    manager
        .delete_device("real-mgr-1")
        .await
        .expect("delete_device");
    assert!(!db_path.exists());
    assert!(
        DeviceRepo::get_optional(&pool, "real-mgr-1")
            .await
            .expect("get_optional")
            .is_none()
    );

    manager.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn real_backend_default_new_constructs_cleanly() {
    let dir = temp_dir("default-new");
    let backend = WhatsAppRustBackend::new();
    let session_path = dir.join("sessions").join("default-dev.db");
    let (tx, _rx) = broadcast::channel(16);

    let client = backend
        .create_device_client("default-dev", &session_path, tx)
        .await
        .expect("create_device_client");
    assert_eq!(client.device_id(), "default-dev");
    assert!(!client.status().await.is_logged_in);

    client.shutdown().await.expect("shutdown");
    let _ = std::fs::remove_dir_all(&dir);
}
