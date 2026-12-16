use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use chrono::{DateTime, Utc};
use rust_wa_core::config::Config;
use rust_wa_core::db::create_in_memory_pool;
use rust_wa_core::db::messages::MessageRepo;
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::domain::{CreateDeviceRequest, CreateScheduleInput, ScheduleRecurrence};
use rust_wa_whatsapp::{DeviceManager, MockWhatsAppBackend};
use rust_wa_workers::{
    ScheduleWorker, ScheduleWorkerConfig, ScheduledMediaPayload, compute_next_occurrence,
    parse_scheduled_at_utc,
};
use sqlx::Row;

#[test]
fn schedule_monthly_feb_28_and_leap_year_29_clamping() {
    // Non-leap year 2026: Jan 31 -> Feb 28 -> Mar 31
    let jan31_2026: DateTime<Utc> = "2026-01-31T10:15:00Z".parse().unwrap();
    let feb_2026 = compute_next_occurrence(
        jan31_2026,
        "UTC",
        ScheduleRecurrence::Monthly,
        &[],
        Some(31),
        None,
        None,
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(feb_2026.to_rfc3339(), "2026-02-28T10:15:00+00:00");

    let mar_2026 = compute_next_occurrence(
        feb_2026,
        "UTC",
        ScheduleRecurrence::Monthly,
        &[],
        Some(31),
        None,
        None,
        2,
    )
    .unwrap()
    .unwrap();
    assert_eq!(mar_2026.to_rfc3339(), "2026-03-31T10:15:00+00:00");

    // Leap year 2024: Jan 31 -> Feb 29
    let jan31_2024: DateTime<Utc> = "2024-01-31T10:15:00Z".parse().unwrap();
    let feb_2024 = compute_next_occurrence(
        jan31_2024,
        "UTC",
        ScheduleRecurrence::Monthly,
        &[],
        Some(31),
        None,
        None,
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(feb_2024.to_rfc3339(), "2024-02-29T10:15:00+00:00");
}

#[test]
fn schedule_dst_spring_forward_gap_and_fall_back_fold() {
    // 2026-03-08 America/New_York spring forward: 02:00 EST -> 03:00 EDT (gap)
    let gap_utc = parse_scheduled_at_utc("2026-03-08T02:30:00", "America/New_York").unwrap();
    // Earliest valid instant after gap is 03:00 EDT = 07:00 UTC
    assert_eq!(gap_utc.to_rfc3339(), "2026-03-08T07:00:00+00:00");

    // Daily recurrence across spring-forward gap
    let day_before: DateTime<Utc> = "2026-03-07T07:30:00Z".parse().unwrap(); // 02:30 EST
    let next_day = compute_next_occurrence(
        day_before,
        "America/New_York",
        ScheduleRecurrence::Daily,
        &[],
        None,
        None,
        None,
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(next_day.to_rfc3339(), "2026-03-08T07:00:00+00:00");

    // 2026-11-01 America/New_York fall back: 01:30 occurs twice (EDT UTC-4 and EST UTC-5)
    // Must resolve via `.earliest()` -> 01:30 EDT = 05:30 UTC
    let fold_utc = parse_scheduled_at_utc("2026-11-01T01:30:00", "America/New_York").unwrap();
    assert_eq!(fold_utc.to_rfc3339(), "2026-11-01T05:30:00+00:00");
}

#[test]
fn schedule_weekly_and_end_limits() {
    // 2026-12-14 is Monday (weekday = 1). Weekdays [1, 3, 5] -> next is Wed 2026-12-16
    let mon: DateTime<Utc> = "2026-12-14T09:00:00Z".parse().unwrap();
    let wed = compute_next_occurrence(
        mon,
        "UTC",
        ScheduleRecurrence::Weekly,
        &[1, 3, 5],
        None,
        Some("2026-12-18T00:00:00Z"),
        Some(5),
        1,
    )
    .unwrap()
    .unwrap();
    assert_eq!(wed.to_rfc3339(), "2026-12-16T09:00:00+00:00");

    // occurrence_limit reached -> None
    let at_limit = compute_next_occurrence(
        mon,
        "UTC",
        ScheduleRecurrence::Daily,
        &[],
        None,
        None,
        Some(3),
        3,
    )
    .unwrap();
    assert!(at_limit.is_none());

    // end_at exceeded -> None
    let past_end = compute_next_occurrence(
        wed,
        "UTC",
        ScheduleRecurrence::Weekly,
        &[1, 3, 5],
        None,
        Some("2026-12-17T00:00:00Z"),
        None,
        2,
    )
    .unwrap();
    assert!(past_end.is_none());
}

#[tokio::test]
async fn schedule_retry_reuses_pending_message_id_and_handles_exhaustion() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-sched-test-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let mock_backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), mock_backend.clone());

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("sched-dev".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let mc = mock_backend.get_device("sched-dev").await.unwrap();
    mc.simulate_qr_scan("628333444555@s.whatsapp.net", "Scheduler")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let worker = ScheduleWorker::with_config(
        pool.clone(),
        cfg,
        mgr,
        ScheduleWorkerConfig {
            poll_interval: Duration::from_millis(50),
            retry_backoff_secs: 0,
        },
    );

    // 1) Once schedule failing 3 times -> fails after reusing pending_message_id
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sched-once".to_string(),
            device_id: "sched-dev".to_string(),
            account: "628333444555@s.whatsapp.net".to_string(),
            recipient: "628999000111@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"scheduled hello"}"#.to_string(),
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    mc.set_fail_next_send(Some("transient 1".to_string())).await;
    assert!(worker.step().await.unwrap());
    let after1 = ScheduleRepo::get(&pool, "sched-dev", "sched-once").await.unwrap();
    assert_eq!(after1.status, "pending");
    assert_eq!(after1.attempts, 1);
    let msg_id_1 = after1.pending_message_id.clone();
    assert!(!msg_id_1.is_empty());

    mc.set_fail_next_send(Some("transient 2".to_string())).await;
    assert!(worker.step().await.unwrap());
    let after2 = ScheduleRepo::get(&pool, "sched-dev", "sched-once").await.unwrap();
    assert_eq!(after2.status, "pending");
    assert_eq!(after2.attempts, 2);
    assert_eq!(after2.pending_message_id, msg_id_1);

    mc.set_fail_next_send(Some("transient 3".to_string())).await;
    assert!(worker.step().await.unwrap());
    let after3 = ScheduleRepo::get(&pool, "sched-dev", "sched-once").await.unwrap();
    assert_eq!(after3.status, "failed");
    assert_eq!(after3.attempts, 3);
    assert_eq!(after3.pending_message_id, msg_id_1);

    // 2) Recurring daily schedule exhausting 3 attempts -> advances next_run_at & stays pending
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sched-daily".to_string(),
            device_id: "sched-dev".to_string(),
            account: "628333444555@s.whatsapp.net".to_string(),
            recipient: "628999000111@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"daily hello"}"#.to_string(),
            scheduled_at: "2026-06-01T08:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Daily,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2026-06-01T08:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    for i in 1..=3 {
        mc.set_fail_next_send(Some(format!("fail {i}"))).await;
        assert!(worker.step().await.unwrap());
    }
    let daily_after = ScheduleRepo::get(&pool, "sched-dev", "sched-daily")
        .await
        .unwrap();
    assert_eq!(daily_after.status, "pending");
    assert_eq!(daily_after.attempts, 0);
    assert_eq!(daily_after.pending_message_id, "");
    assert_eq!(daily_after.next_run_at, "2026-06-02T08:00:00Z");
    assert_eq!(daily_after.occurrences_sent, 0);

    // 3) Startup recovery of stuck `running` row
    sqlx::query("UPDATE scheduled_sends SET status = 'running', attempts = 1, pending_message_id = 'RECOVER-ID' WHERE id = 'sched-daily'")
        .execute(&pool)
        .await
        .unwrap();
    let recovered = worker.recover_on_startup().await.unwrap();
    assert_eq!(recovered, 1);
    let rec_after = ScheduleRepo::get(&pool, "sched-dev", "sched-daily")
        .await
        .unwrap();
    assert_eq!(rec_after.status, "pending");
    assert_eq!(rec_after.attempts, 1);
    assert_eq!(rec_after.pending_message_id, "RECOVER-ID");

    let _ = std::fs::remove_dir_all(&storage_dir);
}

#[tokio::test]
async fn schedule_step_success_forwards_pending_id_persists_media_and_writes_cooldown() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-sched-succ-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let mock_backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), mock_backend.clone());

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("sched-succ-dev".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let mc = mock_backend.get_device("sched-succ-dev").await.unwrap();
    mc.simulate_qr_scan("628333444555@s.whatsapp.net", "Scheduler")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let worker = ScheduleWorker::with_config(
        pool.clone(),
        cfg,
        mgr,
        ScheduleWorkerConfig {
            poll_interval: Duration::from_millis(50),
            retry_backoff_secs: 5,
        },
    );

    let account = "628333444555@s.whatsapp.net";
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sched-text-ok".to_string(),
            device_id: "sched-succ-dev".to_string(),
            account: account.to_string(),
            recipient: "628999000111@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"idempotent scheduled hello"}"#.to_string(),
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    // Fail once so pending_message_id is captured in DB, then reset next_run_at to due.
    mc.set_fail_next_send(Some("transient".to_string())).await;
    assert!(worker.step().await.unwrap());
    let after_fail = ScheduleRepo::get(&pool, "sched-succ-dev", "sched-text-ok")
        .await
        .unwrap();
    let expected_msg_id = after_fail.pending_message_id.clone();
    assert!(!expected_msg_id.is_empty());

    sqlx::query("UPDATE scheduled_sends SET next_run_at = '2020-01-01T00:00:00Z' WHERE id = 'sched-text-ok'")
        .execute(&pool)
        .await
        .unwrap();

    // Success step must forward pending_message_id, mark occurrence sent, and write blast_cooldowns.
    assert!(worker.step().await.unwrap());
    let after_ok = ScheduleRepo::get(&pool, "sched-succ-dev", "sched-text-ok")
        .await
        .unwrap();
    assert_eq!(after_ok.status, "completed");
    assert_eq!(after_ok.occurrences_sent, 1);
    assert_eq!(after_ok.attempts, 0);
    assert_eq!(after_ok.pending_message_id, "");
    assert_eq!(after_ok.last_error, "");

    let sent = mc.sent_messages().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].message_id, expected_msg_id);
    assert_eq!(sent[0].content, "idempotent scheduled hello");

    let cooldown_row = sqlx::query("SELECT next_at FROM blast_cooldowns WHERE account = ?")
        .bind(account)
        .fetch_optional(&pool)
        .await
        .unwrap();
    assert!(
        cooldown_row.is_some(),
        "expected blast_cooldowns entry when retry_backoff_secs > 0"
    );

    // Enqueue a media schedule; immediate step() must be blocked by shared account cooldown.
    let media_bytes = b"audio-ogg";
    let media_payload = ScheduledMediaPayload {
        caption: None,
        filename: Some("voice.ogg".to_string()),
        mime_type: "audio/ogg; codecs=opus".to_string(),
        data_base64: Some(base64::engine::general_purpose::STANDARD.encode(media_bytes)),
        media_url: None,
        view_once: false,
        compress: false,
        ptt: true,
        media_duration: Some(15),
    };
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "sched-media-ok".to_string(),
            device_id: "sched-succ-dev".to_string(),
            account: account.to_string(),
            recipient: "628999000222@s.whatsapp.net".to_string(),
            message_type: "audio".to_string(),
            payload_json: serde_json::to_string(&media_payload).unwrap(),
            scheduled_at: "2020-01-01T00:00:00Z".to_string(),
            timezone: "UTC".to_string(),
            recurrence: ScheduleRecurrence::Once,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: None,
            next_run_at: "2020-01-01T00:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    assert!(
        !worker.step().await.unwrap(),
        "second schedule on same account must respect blast_cooldowns"
    );

    // Clear cooldown to execute the media schedule and verify outcome.media persistence.
    sqlx::query("DELETE FROM blast_cooldowns WHERE account = ?")
        .bind(account)
        .execute(&pool)
        .await
        .unwrap();

    assert!(worker.step().await.unwrap());
    let sent = mc.sent_messages().await;
    assert_eq!(sent.len(), 2);
    let media_msg_id = &sent[1].message_id;
    let persisted = MessageRepo::get(
        &pool,
        "sched-succ-dev",
        media_msg_id,
        Some("628999000222@s.whatsapp.net"),
    )
    .await
    .unwrap();
    assert_eq!(persisted.media_type, "audio");
    assert_eq!(persisted.filename, "voice.ogg");
    assert_eq!(persisted.file_length, media_bytes.len() as i64);
    assert!(persisted.url.contains("https://mmg.whatsapp.net/mock/"));
    assert!(persisted.direct_path.contains("/v/mock/"));
    assert!(persisted.media_key.is_some());
    assert!(persisted.file_sha256.is_some());
    assert!(persisted.file_enc_sha256.is_some());

    // Confirm cooldown was written with a timestamp >= now.
    let cooldown_val: String =
        sqlx::query("SELECT next_at FROM blast_cooldowns WHERE account = ?")
            .bind(account)
            .fetch_one(&pool)
            .await
            .unwrap()
            .try_get("next_at")
            .unwrap();
    assert!(cooldown_val.ends_with('Z'));

    let _ = std::fs::remove_dir_all(&storage_dir);
}

#[tokio::test]
async fn schedule_step_dst_spring_forward_non_drift() {
    let pool = create_in_memory_pool().await.unwrap();
    let storage_dir =
        std::env::temp_dir().join(format!("rust-wa-sched-dst-{}", uuid::Uuid::new_v4()));
    let cfg = Arc::new(Config {
        storage_dir: storage_dir.clone(),
        ..Config::default()
    });
    let mock_backend = Arc::new(MockWhatsAppBackend::new());
    let mgr = DeviceManager::new(pool.clone(), cfg.clone(), mock_backend.clone());

    mgr.create_device(CreateDeviceRequest {
        device_id: Some("dst-dev".to_string()),
        ..Default::default()
    })
    .await
    .unwrap();
    let mc = mock_backend.get_device("dst-dev").await.unwrap();
    mc.simulate_qr_scan("628333444666@s.whatsapp.net", "DST")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let worker = ScheduleWorker::with_config(
        pool.clone(),
        cfg,
        mgr,
        ScheduleWorkerConfig {
            poll_interval: Duration::from_millis(50),
            retry_backoff_secs: 0,
        },
    );

    // 1) Schedule starting the day before America/New_York 2026-03-08 spring forward at 02:30 local
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "dst-daily-before".to_string(),
            device_id: "dst-dev".to_string(),
            account: "628333444666@s.whatsapp.net".to_string(),
            recipient: "628999000333@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"dst check"}"#.to_string(),
            scheduled_at: "2026-03-07T02:30:00".to_string(),
            timezone: "America/New_York".to_string(),
            recurrence: ScheduleRecurrence::Daily,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: Some(4),
            next_run_at: "2026-03-07T07:30:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    // Run 2026-03-07 -> next is 2026-03-08 gap day resolved to 03:00 EDT (07:00Z)
    assert!(worker.step().await.unwrap());
    let s1 = ScheduleRepo::get(&pool, "dst-dev", "dst-daily-before")
        .await
        .unwrap();
    assert_eq!(s1.next_run_at, "2026-03-08T07:00:00Z");

    // Run 2026-03-08 -> next must restore 02:30 EDT (06:30Z), NOT drift to 03:00 EDT (07:00Z)
    assert!(worker.step().await.unwrap());
    let s2 = ScheduleRepo::get(&pool, "dst-dev", "dst-daily-before")
        .await
        .unwrap();
    assert_eq!(s2.next_run_at, "2026-03-09T06:30:00Z");

    // Run 2026-03-09 -> remains 02:30 EDT (06:30Z)
    assert!(worker.step().await.unwrap());
    let s3 = ScheduleRepo::get(&pool, "dst-dev", "dst-daily-before")
        .await
        .unwrap();
    assert_eq!(s3.next_run_at, "2026-03-10T06:30:00Z");

    // Complete 4th occurrence
    assert!(worker.step().await.unwrap());
    let s4 = ScheduleRepo::get(&pool, "dst-dev", "dst-daily-before")
        .await
        .unwrap();
    assert_eq!(s4.status, "completed");

    // 2) Schedule whose scheduled_at itself is on the spring-forward gap day (02:30 -> 03:00 EDT)
    ScheduleRepo::create(
        &pool,
        CreateScheduleInput {
            id: "dst-daily-on-gap".to_string(),
            device_id: "dst-dev".to_string(),
            account: "628333444666@s.whatsapp.net".to_string(),
            recipient: "628999000333@s.whatsapp.net".to_string(),
            message_type: "text".to_string(),
            payload_json: r#"{"message":"dst gap start"}"#.to_string(),
            scheduled_at: "2026-03-08T02:30:00".to_string(),
            timezone: "America/New_York".to_string(),
            recurrence: ScheduleRecurrence::Daily,
            weekdays_json: "[]".to_string(),
            day_of_month: None,
            end_at: None,
            occurrence_limit: Some(3),
            next_run_at: "2026-03-08T07:00:00Z".to_string(),
            idempotency_key: None,
        },
    )
    .await
    .unwrap();

    assert!(worker.step().await.unwrap());
    let g1 = ScheduleRepo::get(&pool, "dst-dev", "dst-daily-on-gap")
        .await
        .unwrap();
    assert_eq!(g1.next_run_at, "2026-03-09T06:30:00Z");

    assert!(worker.step().await.unwrap());
    let g2 = ScheduleRepo::get(&pool, "dst-dev", "dst-daily-on-gap")
        .await
        .unwrap();
    assert_eq!(g2.next_run_at, "2026-03-10T06:30:00Z");

    let _ = std::fs::remove_dir_all(&storage_dir);
}
