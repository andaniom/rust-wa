mod common;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use base64::Engine;
use serde_json::{Value, json};

use crate::common::{MultipartPart, TestHarness, build_multipart_body};

#[tokio::test]
async fn blast_preview_create_step_pause_resume_cancel_and_complete() {
    let h = TestHarness::new().await;
    h.create_and_pair_device("blast-dev", "628111000222", "BlastSender")
        .await;

    let csv_data = b"phone,name,code\n+628123456789,Alice,A1\n628123456789,AliceDup,A2\n628987654321,Bob,B1\n628555666777,Carol,C1\n";

    // 1. Preview blast CSV (verifies template rendering, duplicate JID skipped count, and sender_ref)
    let (ct, body) = build_multipart_body(
        "BLASTPREV",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "list.csv",
                content_type: "text/csv",
                bytes: csv_data,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}, code={{code}}",
            },
        ],
    );
    let (st, _, prev_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let prev: Value = serde_json::from_slice(&prev_bytes).unwrap();
    assert_eq!(prev["results"]["total_recipients"], 3);
    assert_eq!(prev["results"]["skipped_duplicates"], 1);
    assert_eq!(
        prev["results"]["preview"][0]["rendered_message"],
        "Hi Alice, code=A1"
    );
    let sender_ref = prev["results"]["sender_ref"]
        .as_str()
        .expect("sender_ref")
        .to_string();

    // 2. Create 3-recipient blast
    let (ct, body) = build_multipart_body(
        "BLASTCREATE",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "list.csv",
                content_type: "text/csv",
                bytes: csv_data,
            },
            MultipartPart::Text {
                name: "name",
                value: "Promo Campaign",
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hi {{name}}, code={{code}}",
            },
            MultipartPart::Text {
                name: "interval_seconds",
                value: "2",
            },
            MultipartPart::Text {
                name: "sender_ref",
                value: &sender_ref,
            },
        ],
    );
    let (st, _, created_bytes) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let created: Value = serde_json::from_slice(&created_bytes).unwrap();
    let blast_id = created["results"]["id"].as_str().unwrap().to_string();
    assert_eq!(created["results"]["pending"], 3);
    assert_eq!(created["results"]["sent"], 0);

    // 3. List & get blast + recipients
    let (st, _, list_resp) = h.request_json(Method::GET, "/send/blasts", &[], None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list_resp["results"]["pagination"]["total"], 1);

    let (st, _, recips_resp) = h
        .request_json(
            Method::GET,
            &format!("/send/blasts/{blast_id}/recipients"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(recips_resp["results"]["pagination"]["total"], 3);

    // 4. Execute 1 step via BlastWorker -> 1st recipient sent
    assert!(h.blast_worker.step().await.unwrap());
    let (st, _, after_one) = h
        .request_json(Method::GET, &format!("/send/blasts/{blast_id}"), &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(after_one["results"]["sent"], 1);
    assert_eq!(after_one["results"]["pending"], 2);
    assert_eq!(h.backend.sent_messages("blast-dev").await.len(), 1);

    // 5. Pause -> Resume -> Cancel remaining recipients
    let (st, _, paused) = h
        .request_json(
            Method::POST,
            &format!("/send/blasts/{blast_id}/pause"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(paused["results"]["status"], "paused");

    let (st, _, resumed) = h
        .request_json(
            Method::POST,
            &format!("/send/blasts/{blast_id}/resume"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_ne!(resumed["results"]["status"], "paused");

    let (st, _, cancelled) = h
        .request_json(
            Method::POST,
            &format!("/send/blasts/{blast_id}/cancel"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cancelled["results"]["status"], "cancelled");
    assert_eq!(cancelled["results"]["sent"], 1);
    assert_eq!(cancelled["results"]["cancelled"], 2);
    assert_eq!(cancelled["results"]["pending"], 0);

    // 6. Create a second 1-recipient blast and verify completion when cooldown expires
    tokio::time::sleep(std::time::Duration::from_millis(2100)).await;
    let single_csv = b"phone,name\n628444555666,Dan\n";
    let (ct, body) = build_multipart_body(
        "BLASTSINGLE",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "one.csv",
                content_type: "text/csv",
                bytes: single_csv,
            },
            MultipartPart::Text {
                name: "name",
                value: "Single Blast",
            },
            MultipartPart::Text {
                name: "message_type",
                value: "text",
            },
            MultipartPart::Text {
                name: "template",
                value: "Hello {{name}}!",
            },
            MultipartPart::Text {
                name: "interval_seconds",
                value: "2",
            },
            MultipartPart::Text {
                name: "sender_ref",
                value: &sender_ref,
            },
        ],
    );
    let (st, _, b2_bytes) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let b2: Value = serde_json::from_slice(&b2_bytes).unwrap();
    let b2_id = b2["results"]["id"].as_str().unwrap();

    assert!(h.blast_worker.step().await.unwrap());
    let (st, _, b2_done) = h
        .request_json(Method::GET, &format!("/send/blasts/{b2_id}"), &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(b2_done["results"]["status"], "completed");
    assert_eq!(b2_done["results"]["sent"], 1);
}

#[tokio::test]
async fn scheduled_send_lifecycle_and_worker_delivery() {
    let h = TestHarness::new().await;
    h.create_and_pair_device("sched-dev", "628111000333", "SchedSender")
        .await;

    // 1. Future schedule -> list, get, pause, resume, cancel
    let (st, _, fut_resp) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[],
            Some(&json!({
                "phone": "628999111222",
                "message": "Future greeting",
                "scheduled_at": "2099-06-15T10:00:00",
                "timezone": "America/New_York"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(fut_resp["results"]["status"], "scheduled");
    let fut_id = fut_resp["results"]["schedule_id"]
        .as_str()
        .unwrap()
        .to_string();

    let (st, _, list) = h
        .request_json(Method::GET, "/send/schedules", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(list["results"]["pagination"]["total"], 1);

    let (st, _, detail) = h
        .request_json(
            Method::GET,
            &format!("/send/schedules/{fut_id}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detail["results"]["timezone"], "America/New_York");

    let (st, _, paused) = h
        .request_json(
            Method::POST,
            &format!("/send/schedules/{fut_id}/pause"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(paused["results"]["status"], "paused");

    let (st, _, resumed) = h
        .request_json(
            Method::POST,
            &format!("/send/schedules/{fut_id}/resume"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(resumed["results"]["status"], "pending");

    let (st, _, cancelled) = h
        .request_json(
            Method::POST,
            &format!("/send/schedules/{fut_id}/cancel"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(cancelled["results"]["status"], "cancelled");

    // 2. Due schedule -> ScheduleWorker::step() delivers it
    let (st, _, due_resp) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[],
            Some(&json!({
                "phone": "628999111333",
                "message": "Due scheduled message",
                "scheduled_at": "2020-01-01T08:00:00",
                "timezone": "UTC"
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let due_id = due_resp["results"]["schedule_id"]
        .as_str()
        .unwrap()
        .to_string();

    assert!(h.schedule_worker.step().await.unwrap());
    let (st, _, after) = h
        .request_json(
            Method::GET,
            &format!("/send/schedules/{due_id}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(after["results"]["status"], "completed");
    assert_eq!(after["results"]["occurrences_sent"], 1);

    let sent = h.backend.sent_messages("sched-dev").await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].content, "Due scheduled message");
}

#[tokio::test]
async fn blast_idempotency_conflict_media_blast_and_recurring_schedule_execution() {
    let h = TestHarness::new().await;
    h.create_and_pair_device("bs-adv", "628111000444", "BsAdv")
        .await;

    // 1. Preview to get sender_ref
    let csv_data = b"phone,name\n628123450001,Ana\n";
    let (ct, body) = build_multipart_body(
        "PREVADV",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "list.csv",
                content_type: "text/csv",
                bytes: csv_data,
            },
            MultipartPart::Text {
                name: "message_type",
                value: "image",
            },
            MultipartPart::Text {
                name: "template",
                value: "Promo {{name}}",
            },
        ],
    );
    let (st, _, prev_bytes) = h
        .request(
            Method::POST,
            "/send/blasts/preview",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let prev: Value = serde_json::from_slice(&prev_bytes).unwrap();
    let sender_ref = prev["results"]["sender_ref"].as_str().unwrap().to_string();

    // 2. Invalid sender_ref rejected
    let (ct, body) = build_multipart_body(
        "BADREF",
        &[
            MultipartPart::File {
                name: "recipients_csv",
                filename: "list.csv",
                content_type: "text/csv",
                bytes: csv_data,
            },
            MultipartPart::Text { name: "name", value: "BadRef" },
            MultipartPart::Text { name: "message_type", value: "text" },
            MultipartPart::Text { name: "template", value: "Hi" },
            MultipartPart::Text { name: "interval_seconds", value: "2" },
            MultipartPart::Text { name: "sender_ref", value: "wrong-sender-ref" },
        ],
    );
    let (st, _, bad_bytes) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let bad_json: Value = serde_json::from_slice(&bad_bytes).unwrap();
    assert_eq!(bad_json["code"], "INVALID_REQUEST");

    // 3. Create media blast with Idempotency-Key + 409 IDEMPOTENCY_KEY_REUSED on mismatch
    let img_b64 = base64::engine::general_purpose::STANDARD.encode(b"blast-image-data");
    let make_blast = |title: &str| {
        build_multipart_body(
            "IMG_BLAST",
            &[
                MultipartPart::File {
                    name: "recipients_csv",
                    filename: "list.csv",
                    content_type: "text/csv",
                    bytes: csv_data,
                },
                MultipartPart::Text { name: "name", value: title },
                MultipartPart::Text { name: "message_type", value: "image" },
                MultipartPart::Text { name: "template", value: "Promo {{name}}" },
                MultipartPart::Text { name: "interval_seconds", value: "2" },
                MultipartPart::Text { name: "sender_ref", value: &sender_ref },
                MultipartPart::Text { name: "content_base64", value: &img_b64 },
            ],
        )
    };
    let (ct1, body1) = make_blast("Image Blast 1");
    let (st, _, _) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[
                (header::CONTENT_TYPE.as_str(), &ct1),
                ("Idempotency-Key", "blast-conflict-key"),
            ],
            Body::from(body1),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (ct2, body2) = make_blast("Image Blast Different Name");
    let (st, _, conflict_bytes) = h
        .request(
            Method::POST,
            "/send/blasts",
            &[
                (header::CONTENT_TYPE.as_str(), &ct2),
                ("Idempotency-Key", "blast-conflict-key"),
            ],
            Body::from(body2),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let conflict: Value = serde_json::from_slice(&conflict_bytes).unwrap();
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    assert!(h.blast_worker.step().await.unwrap());
    let sent = h.backend.sent_messages("bs-adv").await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].media_type.as_deref(), Some("image"));

    // 4. Recurring daily scheduled video with occurrence_limit = 2 and media_duration
    sqlx::query("DELETE FROM blast_cooldowns")
        .execute(&h.pool)
        .await
        .unwrap();
    let vid_b64 = base64::engine::general_purpose::STANDARD.encode(b"sched-video-bytes");
    let (st, _, sched_resp) = h
        .request_json(
            Method::POST,
            "/send/video",
            &[],
            Some(&json!({
                "phone": "628123450002",
                "caption": "Daily clip",
                "content_base64": vid_b64,
                "media_duration": 42,
                "scheduled_at": "2020-01-01T08:00:00",
                "timezone": "UTC",
                "recurrence": "daily",
                "occurrence_limit": 2
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "scheduled video: {sched_resp}");
    let sid = sched_resp["results"]["schedule_id"]
        .as_str()
        .unwrap()
        .to_string();

    assert!(h.schedule_worker.step().await.unwrap());
    let (st, _, after_one) = h
        .request_json(Method::GET, &format!("/send/schedules/{sid}"), &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(after_one["results"]["status"], "pending");
    assert_eq!(after_one["results"]["occurrences_sent"], 1);

    // Clear cooldown & force second occurrence due
    sqlx::query("DELETE FROM blast_cooldowns")
        .execute(&h.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE scheduled_sends SET next_run_at = '2020-01-02T08:00:00Z' WHERE id = ?")
        .bind(&sid)
        .execute(&h.pool)
        .await
        .unwrap();

    assert!(h.schedule_worker.step().await.unwrap());
    let (st, _, after_two) = h
        .request_json(Method::GET, &format!("/send/schedules/{sid}"), &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(after_two["results"]["status"], "completed");
    assert_eq!(after_two["results"]["occurrences_sent"], 2);
}
