mod common;

use std::collections::HashSet;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use base64::Engine;
use bytes::Bytes;
use rust_wa_core::db::messages::{MessageRepo, UpsertMessageParams};
use rust_wa_core::domain::{
    AvatarResult, BackendEvent, BusinessProfileResult, ContactEntry, DownloadedMedia,
    JoinRequestEntry, MessageEventPayload, NewsletterInfoResult, NewsletterMessageResult,
};
use serde_json::{Value, json};

use crate::common::{MultipartPart, TestHarness, build_multipart_body, wait_until};

#[tokio::test]
async fn device_lifecycle_multi_account_resolution_and_teardown() {
    let h = TestHarness::new().await;

    // 0 devices -> resolving device-scoped endpoint fails with 400 DEVICE_ID_REQUIRED
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[],
            Some(&json!({ "phone": "628111222333", "message": "hello" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "DEVICE_ID_REQUIRED");

    // Non-empty proxy_url is rejected with 400 INVALID_REQUEST
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/devices",
            &[],
            Some(&json!({
                "device_id": "bad-proxy",
                "proxy_url": "http://127.0.0.1:8080"
            })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "INVALID_REQUEST");

    // Create Device 1 & QR login
    let (status, _, dev1) = h
        .request_json(
            Method::POST,
            "/devices",
            &[],
            Some(&json!({ "device_id": "dev-qr", "display_name": "QR Device" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(dev1["code"], "SUCCESS");
    assert_eq!(dev1["results"]["device_id"], "dev-qr");
    assert_eq!(dev1["results"]["is_logged_in"], false);

    // Single-device fallback works when exactly 1 device exists (even before login, returns 409 DEVICE_NOT_LOGGED_IN instead of 400)
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[],
            Some(&json!({ "phone": "628111222333", "message": "hi" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "DEVICE_NOT_LOGGED_IN");

    // Unknown explicit device_id -> 404 DEVICE_NOT_FOUND
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("X-Device-Id", "does-not-exist")],
            Some(&json!({ "phone": "628111222333", "message": "hi" })),
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["code"], "DEVICE_NOT_FOUND");

    // QR login endpoint
    let (status, _, qr) = h
        .request_json(Method::GET, "/devices/dev-qr/login", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        qr["results"]["qr_code"]
            .as_str()
            .unwrap()
            .starts_with("2@mock-qr-dev-qr-")
    );
    assert!(
        qr["results"]["qr_image_base64"]
            .as_str()
            .unwrap()
            .starts_with("data:image/png;base64,")
    );

    h.backend
        .simulate_qr_scan("dev-qr", "628111000001", "Alice QR")
        .await
        .unwrap();

    wait_until(|| async {
        let (st, _, res) = h
            .request_json(Method::GET, "/devices/dev-qr/status", &[], None)
            .await;
        st == StatusCode::OK && res["results"]["is_logged_in"] == true
    })
    .await;

    // Create Device 2 & Pairing code login
    let (status, _, _) = h
        .request_json(
            Method::POST,
            "/devices",
            &[],
            Some(&json!({ "device_id": "dev-code", "display_name": "Code Device" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, code_resp) = h
        .request_json(
            Method::POST,
            "/devices/dev-code/login/code",
            &[],
            Some(&json!({ "phone": "+628111000002" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        code_resp["results"]["pair_code"]
            .as_str()
            .unwrap()
            .starts_with("PAIR")
    );

    h.backend
        .simulate_pair_code_complete("dev-code", "628111000002", "Bob Code")
        .await
        .unwrap();

    wait_until(|| async {
        let (st, _, res) = h
            .request_json(Method::GET, "/devices/dev-code", &[], None)
            .await;
        st == StatusCode::OK
            && res["results"]["is_logged_in"] == true
            && res["results"]["sender_ref"].as_str().is_some()
    })
    .await;

    // GET /devices lists both devices
    let (status, _, list_resp) = h.request_json(Method::GET, "/devices", &[], None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list_resp["results"].as_array().unwrap().len(), 2);

    // With 2 devices, omitted device selector returns 400 DEVICE_ID_REQUIRED
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[],
            Some(&json!({ "phone": "628999000111", "message": "ambiguous" })),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["code"], "DEVICE_ID_REQUIRED");

    // X-Device-Id header routes to dev-qr
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("X-Device-Id", "dev-qr")],
            Some(&json!({ "phone": "628999000111", "message": "via header" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["status"], "sent");
    assert_eq!(h.backend.sent_messages("dev-qr").await.len(), 1);
    assert_eq!(h.backend.sent_messages("dev-code").await.len(), 0);

    // ?device_id= query param routes to dev-code
    let (status, _, body) = h
        .request_json(
            Method::POST,
            "/send/message?device_id=dev-code",
            &[],
            Some(&json!({ "phone": "628999000111", "message": "via query" })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["results"]["status"], "sent");
    assert_eq!(h.backend.sent_messages("dev-code").await.len(), 1);

    // Disconnect & reconnect
    h.backend
        .simulate_disconnect("dev-qr", "blip")
        .await
        .unwrap();
    let (status, _, st_resp) = h
        .request_json(Method::GET, "/devices/dev-qr/status", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(st_resp["results"]["is_connected"], false);

    let (status, _, reconn) = h
        .request_json(Method::POST, "/devices/dev-qr/reconnect", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(reconn["results"]["is_connected"], true);

    // Logout dev-qr
    let (status, _, _) = h
        .request_json(Method::POST, "/devices/dev-qr/logout", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, after_logout) = h
        .request_json(Method::GET, "/devices/dev-qr/status", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(after_logout["results"]["is_logged_in"], false);

    // Delete dev-qr
    let (status, _, _) = h
        .request_json(Method::DELETE, "/devices/dev-qr", &[], None)
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = h
        .request_json(Method::GET, "/devices/dev-qr", &[], None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn messaging_idempotency_media_and_message_actions() {
    let h = TestHarness::new().await;
    let mock_client = h
        .create_and_pair_device("main", "628111111111", "Main")
        .await;

    // Text send with Idempotency-Key replay & 409 conflict
    let text_payload = json!({
        "phone": "628222222222",
        "message": "Idempotent hello"
    });
    let (status, _, first) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("Idempotency-Key", "idem-1")],
            Some(&text_payload),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let msg_id = first["results"]["message_id"].as_str().unwrap().to_string();

    let (status, _, replay) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("Idempotency-Key", "idem-1")],
            Some(&text_payload),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(replay["results"]["message_id"], msg_id);
    assert_eq!(h.backend.sent_messages("main").await.len(), 1);

    // Same key with different payload -> 409 IDEMPOTENCY_KEY_REUSED
    let (status, _, conflict) = h
        .request_json(
            Method::POST,
            "/send/message",
            &[("Idempotency-Key", "idem-1")],
            Some(&json!({ "phone": "628222222222", "message": "Different body" })),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // POST /send/image via multipart/form-data
    let png_bytes = b"\x89PNG\r\n\x1a\nmultipart-image";
    let (ct, body) = build_multipart_body(
        "BOUNDARY1",
        &[
            MultipartPart::Text {
                name: "phone",
                value: "628222222222",
            },
            MultipartPart::Text {
                name: "caption",
                value: "Multipart photo",
            },
            MultipartPart::File {
                name: "image",
                filename: "pic.png",
                content_type: "image/png",
                bytes: png_bytes,
            },
        ],
    );
    let (status, _, img_mp_bytes) = h
        .request(
            Method::POST,
            "/send/image",
            &[(header::CONTENT_TYPE.as_str(), &ct)],
            Body::from(body),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    let img_mp_json: Value = serde_json::from_slice(&img_mp_bytes).unwrap();
    let img_msg_id = img_mp_json["results"]["message_id"]
        .as_str()
        .unwrap()
        .to_string();

    // POST /send/image via application/json content_base64
    let b64_img = base64::engine::general_purpose::STANDARD.encode(b"json-image-bytes");
    let (status, _, img_json) = h
        .request_json(
            Method::POST,
            "/send/image",
            &[],
            Some(&json!({
                "phone": "628222222222",
                "caption": "Base64 photo",
                "filename": "b64.jpg",
                "mime_type": "image/jpeg",
                "content_base64": b64_img
            })),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(img_json["results"]["status"], "sent");

    // Video, Audio, File, Sticker via JSON content_base64
    let sample_b64 = base64::engine::general_purpose::STANDARD.encode(b"media-payload");
    for (path, mime, fname) in [
        ("/send/video", "video/mp4", "clip.mp4"),
        ("/send/audio", "audio/ogg", "voice.ogg"),
        ("/send/file", "application/pdf", "doc.pdf"),
        ("/send/sticker", "image/webp", "sticker.webp"),
    ] {
        let (st, _, res) = h
            .request_json(
                Method::POST,
                path,
                &[],
                Some(&json!({
                    "phone": "628222222222",
                    "filename": fname,
                    "mime_type": mime,
                    "content_base64": sample_b64,
                    "ptt": path == "/send/audio"
                })),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "failed on {path}: {res}");
    }

    // Contact, Link, Location, Poll, Interactive, Presence, Chat Presence
    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/contact",
            &[],
            Some(&json!({ "phone": "628222222222", "contact_name": "Eve", "contact_phone": "628333444555" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/link",
            &[],
            Some(&json!({ "phone": "628222222222", "link": "https://example.org", "caption": "Check" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/location",
            &[],
            Some(&json!({ "phone": "628222222222", "latitude": -6.2, "longitude": 106.8, "name": "HQ" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/poll",
            &[],
            Some(&json!({ "phone": "628222222222", "question": "Lunch?", "options": ["Pizza", "Sushi"], "max_answer": 1 })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/interactive",
            &[],
            Some(&json!({
                "phone": "628222222222",
                "body": "Choose one",
                "footer": "rust-wa",
                "buttons": [{ "id": "b1", "title": "Yes" }]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/presence",
            &[],
            Some(&json!({ "type": "available" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/chat-presence",
            &[],
            Some(&json!({ "phone": "628222222222", "action": "start" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Download media JSON base64 vs ?raw=true binary bytes
    let (st, _, dl_json) = h
        .request_json(
            Method::GET,
            &format!("/message/{img_msg_id}/download"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(dl_json["results"]["data_base64"].as_str().unwrap())
            .unwrap(),
        png_bytes
    );

    let (st, dl_hdrs, raw_bytes) = h
        .request(
            Method::GET,
            &format!("/message/{img_msg_id}/download?raw=true"),
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(dl_hdrs.get(header::CONTENT_TYPE).unwrap(), "image/png");
    assert_eq!(raw_bytes.as_ref(), png_bytes);

    // Disambiguation: seed identical message_id in two different chats -> 400 without chat_jid, 200 with ?chat_jid=
    for chat in ["628333333331@s.whatsapp.net", "628333333332@s.whatsapp.net"] {
        mock_client
            .seed_media(
                chat,
                "DUP-MEDIA-1",
                DownloadedMedia {
                    data: Bytes::from_static(b"disambiguated"),
                    mime_type: "text/plain".to_string(),
                    filename: "note.txt".to_string(),
                    media_type: "document".to_string(),
                },
            )
            .await;
        MessageRepo::upsert(
            &h.pool,
            UpsertMessageParams {
                id: "DUP-MEDIA-1".to_string(),
                chat_jid: chat.to_string(),
                device_id: "main".to_string(),
                sender: chat.to_string(),
                sender_name: "Peer".to_string(),
                content: "doc".to_string(),
                timestamp: "2026-12-15T12:00:00Z".to_string(),
                is_from_me: false,
                media_type: "document".to_string(),
                filename: "note.txt".to_string(),
                mime_type: "text/plain".to_string(),
                url: String::new(),
                direct_path: String::new(),
                media_key: None,
                file_sha256: None,
                file_enc_sha256: None,
                file_length: 13,
                context_metadata: String::new(),
            },
        )
        .await
        .unwrap();
    }
    let (st, _, err_body) = h
        .request_json(Method::GET, "/message/DUP-MEDIA-1/download", &[], None)
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err_body["code"], "INVALID_REQUEST");

    let (st, _, ok_dl) = h
        .request_json(
            Method::GET,
            "/message/DUP-MEDIA-1/download?chat_jid=628333333332@s.whatsapp.net",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ok_dl["results"]["chat_jid"], "628333333332@s.whatsapp.net");

    // Message actions on msg_id + DB state verification via GET /chat/{jid}/messages
    for (suffix, body) in [
        ("reaction", json!({ "phone": "628222222222", "emoji": "🔥" })),
        ("update", json!({ "phone": "628222222222", "message": "Edited text" })),
        ("read", json!({ "phone": "628222222222" })),
        ("played", json!({ "phone": "628222222222" })),
        ("star", json!({ "phone": "628222222222" })),
        ("pin", json!({ "phone": "628222222222", "duration": 3600 })),
        ("forward", json!({ "phone": "628222222222", "target_phone": "628444444444" })),
        ("revoke", json!({ "phone": "628222222222" })),
    ] {
        let (st, _, resp) = h
            .request_json(
                Method::POST,
                &format!("/message/{msg_id}/{suffix}"),
                &[],
                Some(&body),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "failed /message/{msg_id}/{suffix}: {resp}");
    }

    let (st, _, msgs_after) = h
        .request_json(
            Method::GET,
            "/chat/628222222222@s.whatsapp.net/messages",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let target_msg = msgs_after["results"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == msg_id)
        .expect("target message in DB");
    assert_eq!(target_msg["is_starred"], true);
    assert_eq!(target_msg["is_pinned"], true);
    assert_eq!(target_msg["is_revoked"], true);
    assert_eq!(target_msg["reactions"][0]["emoji"], "🔥");
    assert_eq!(target_msg["edits"][0]["new_content"], "Edited text");

    for suffix in ["unstar", "unpin", "delete"] {
        let (st, _, resp) = h
            .request_json(
                Method::POST,
                &format!("/message/{msg_id}/{suffix}"),
                &[],
                Some(&json!({ "phone": "628222222222" })),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "failed /message/{msg_id}/{suffix}: {resp}");
    }

    let (st, _, msgs_after_del) = h
        .request_json(
            Method::GET,
            "/chat/628222222222@s.whatsapp.net/messages",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        !msgs_after_del["results"]["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["id"] == msg_id),
        "deleted message must be absent from DB"
    );

    // Health, app/info, app/metrics, /metrics (including media_downloads_total)
    let (st, _, info) = h.request_json(Method::GET, "/app/info", &[], None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(info["results"]["blast_sends"], true);

    let (st, _, app_metrics) = h.request_json(Method::GET, "/app/metrics", &[], None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(app_metrics["results"]["devices"]["total"], 1);
    assert!(
        app_metrics["results"]["media_downloads_total"]
            .as_u64()
            .unwrap_or(0)
            >= 3
    );

    let (st, _, prom_bytes) = h
        .request(Method::GET, "/metrics", &[], Body::empty())
        .await;
    assert_eq!(st, StatusCode::OK);
    let prom_text = String::from_utf8_lossy(&prom_bytes);
    assert!(prom_text.contains("rustwa_devices_total 1"));
    assert!(prom_text.contains("rustwa_media_downloads_total "));
}

#[tokio::test]
async fn user_chat_group_newsletter_and_openapi_verification() {
    let h = TestHarness::new().await;
    let mock_client = h
        .create_and_pair_device("ops", "628100000001", "OpsAccount")
        .await;

    // Seed contacts, avatar, business profile, newsletter, incoming message
    mock_client
        .seed_contact(ContactEntry {
            jid: "628555000111@s.whatsapp.net".to_string(),
            name: Some("Alice Contact".to_string()),
            push_name: Some("Alice".to_string()),
            phone: Some("628555000111".to_string()),
        })
        .await;
    mock_client
        .seed_avatar(
            "628555000111",
            Some(AvatarResult {
                url: "https://example.com/avatar.jpg".to_string(),
                id: "av-1".to_string(),
                avatar_type: "full".to_string(),
            }),
            false,
        )
        .await;
    mock_client
        .seed_business_profile(BusinessProfileResult {
            jid: "628555000111@s.whatsapp.net".to_string(),
            description: Some("Coffee Shop".to_string()),
            category: Some("Cafe".to_string()),
            email: Some("hi@coffee.example".to_string()),
            website: None,
            address: None,
        })
        .await;
    mock_client
        .seed_newsletter(
            NewsletterInfoResult {
                jid: "120363000000000777@newsletter".to_string(),
                name: "Rust News".to_string(),
                description: Some("Weekly updates".to_string()),
                subscriber_count: 100,
                verification: Some("verified".to_string()),
                invite_code: Some("rust-news".to_string()),
                state: Some("active".to_string()),
                role: Some("subscriber".to_string()),
            },
            false,
            vec![NewsletterMessageResult {
                server_id: 10,
                timestamp: "2026-12-15T10:00:00Z".to_string(),
                views: 50,
                message_type: "text".to_string(),
                reactions_count: 2,
                text: Some("Edition #1".to_string()),
            }],
        )
        .await;

    // Inject an incoming chat message
    h.backend
        .inject_incoming_event(
            "ops",
            BackendEvent::Message(Box::new(MessageEventPayload {
                device_id: "ops".to_string(),
                device_jid: "628100000001@s.whatsapp.net".to_string(),
                timestamp: "2026-12-15T12:00:00Z".to_string(),
                id: "IN-CHAT-1".to_string(),
                chat_id: "628555000111@s.whatsapp.net".to_string(),
                from: "628555000111@s.whatsapp.net".to_string(),
                from_name: "Alice".to_string(),
                is_from_me: false,
                body: "Hi from Alice".to_string(),
                media_type: String::new(),
                filename: String::new(),
                mime_type: String::new(),
                url: String::new(),
                direct_path: String::new(),
                media_key: None,
                file_sha256: None,
                file_enc_sha256: None,
                file_length: 0,
                context_metadata: Value::Null,
            })),
        )
        .await
        .unwrap();

    wait_until(|| async {
        let (st, _, chats) = h.request_json(Method::GET, "/chats", &[], None).await;
        st == StatusCode::OK
            && chats["results"]["pagination"]["total"]
                .as_i64()
                .unwrap_or(0)
                >= 1
    })
    .await;

    // User endpoints
    let (st, _, uinfo) = h
        .request_json(Method::GET, "/user/info?phone=628555000111", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(uinfo["results"]["jid"], "628555000111@s.whatsapp.net");

    let (st, _, checks) = h
        .request_json(
            Method::GET,
            "/user/check?phone=628555000111,628555000222",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(checks["results"].as_array().unwrap().len(), 2);

    let (st, _, contacts) = h
        .request_json(Method::GET, "/user/my/contacts", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(contacts["results"]["pagination"]["total"], 1);

    let (st, _, detailed) = h
        .request_json(
            Method::GET,
            "/user/my/contacts/detailed?search=Alice",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(detailed["results"]["pagination"]["total"], 1);

    let (st, _, _) = h
        .request_json(
            Method::GET,
            "/user/avatar?phone=628555000111&is_community=true",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let av_queries = mock_client.avatar_queries().await;
    assert_eq!(
        av_queries.last(),
        Some(&("628555000111@s.whatsapp.net".to_string(), false, true))
    );

    let (av_ct, av_body) = build_multipart_body(
        "AVATARBOUND",
        &[MultipartPart::File {
            name: "avatar",
            filename: "me.png",
            content_type: "image/png",
            bytes: b"png-avatar",
        }],
    );
    let (st, _, _) = h
        .request(
            Method::POST,
            "/user/avatar",
            &[(header::CONTENT_TYPE.as_str(), &av_ct)],
            Body::from(av_body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/user/pushname",
            &[],
            Some(&json!({ "push_name": "UpdatedName" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(Method::GET, "/user/my/privacy", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::GET,
            "/user/business-profile?phone=628555000111",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/user/presence/subscribe",
            &[],
            Some(&json!({ "phone": "628555000111" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/user/block",
            &[],
            Some(&json!({ "phone": "628555000111" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _, bl) = h
        .request_json(Method::GET, "/user/my/blocklist", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bl["results"]["pagination"]["total"], 1);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/user/unblock",
            &[],
            Some(&json!({ "phone": "628555000111" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Chat endpoints
    let (st, _, msgs) = h
        .request_json(
            Method::GET,
            "/chat/628555000111@s.whatsapp.net/messages",
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(msgs["results"]["pagination"]["total"], 1);

    for (path, payload) in [
        ("/chat/628555000111@s.whatsapp.net/pin", json!({ "pinned": true })),
        ("/chat/628555000111@s.whatsapp.net/archive", json!({ "archived": true })),
        (
            "/chat/628555000111@s.whatsapp.net/disappearing",
            json!({ "timer_seconds": 86400 }),
        ),
        ("/chat/628555000111@s.whatsapp.net/read", json!({ "read": true })),
        ("/chat/628555000111@s.whatsapp.net/history", json!({ "count": 10 })),
    ] {
        let (st, _, _) = h.request_json(Method::POST, path, &[], Some(&payload)).await;
        assert_eq!(st, StatusCode::OK, "failed on {path}");
    }

    let (st, _, chats_after) = h
        .request_json(Method::GET, "/chats?archived=true", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let chat_row = chats_after["results"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["jid"] == "628555000111@s.whatsapp.net")
        .expect("updated chat in DB");
    assert_eq!(chat_row["pinned"], true);
    assert_eq!(chat_row["archived"], true);
    assert_eq!(chat_row["ephemeral_expiration"], 86400);
    assert_eq!(chat_row["unread_count"], 0);

    // Group endpoints (including formula-injection neutralization in CSV export)
    let (st, _, grp) = h
        .request_json(
            Method::POST,
            "/group",
            &[],
            Some(&json!({
                "title": "Integration Group",
                "participants": ["628555000111", "=CMD('calc')@s.whatsapp.net"]
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let group_jid = grp["results"]["jid"].as_str().unwrap().to_string();

    let (st, _, my_grps) = h
        .request_json(Method::GET, "/user/my/groups", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(my_grps["results"]["pagination"]["total"], 1);

    let (st, _, ginfo) = h
        .request_json(
            Method::GET,
            &format!("/group/info?group_id={group_jid}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(ginfo["results"]["name"], "Integration Group");

    let (st, _, gparts) = h
        .request_json(
            Method::GET,
            &format!("/group/participants?group_id={group_jid}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(gparts["results"]["pagination"]["total"], 3);

    // Export CSV and assert formula-injection neutralization (`'=CMD...`)
    let (st, exp_hdrs, csv_bytes) = h
        .request(
            Method::GET,
            &format!("/group/participants/export?group_id={group_jid}"),
            &[],
            Body::empty(),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        exp_hdrs
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("text/csv")
    );
    let csv_text = String::from_utf8_lossy(&csv_bytes);
    assert!(
        csv_text.contains("'=CMD('calc')@s.whatsapp.net"),
        "expected formula-injection neutralization in CSV, got: {csv_text}"
    );

    // Add, promote, demote, remove participants
    for path in [
        "/group/participants",
        "/group/participants/promote",
        "/group/participants/demote",
        "/group/participants/remove",
    ] {
        let (st, _, _) = h
            .request_json(
                Method::POST,
                path,
                &[],
                Some(&json!({
                    "group_id": group_jid,
                    "participants": ["628555000999"]
                })),
            )
            .await;
        assert_eq!(st, StatusCode::OK, "failed on {path}");
    }

    // Invite link, info-from-link, join-with-link
    let (st, _, inv) = h
        .request_json(
            Method::GET,
            &format!("/group/invite-link?group_id={group_jid}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let link = inv["results"]["invite_link"].as_str().unwrap().to_string();

    let (st, _, _) = h
        .request_json(
            Method::GET,
            &format!("/group/info-from-link?link={link}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/group/join-with-link",
            &[],
            Some(&json!({ "link": link })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Participant join requests (list, approve, reject)
    mock_client
        .seed_join_request(
            &group_jid,
            JoinRequestEntry {
                jid: "628777111222@s.whatsapp.net".to_string(),
                requested_at: "2026-12-15T12:00:00Z".to_string(),
            },
        )
        .await;
    mock_client
        .seed_join_request(
            &group_jid,
            JoinRequestEntry {
                jid: "628777111333@s.whatsapp.net".to_string(),
                requested_at: "2026-12-15T12:00:00Z".to_string(),
            },
        )
        .await;

    let (st, _, reqs) = h
        .request_json(
            Method::GET,
            &format!("/group/participant-requests?group_id={group_jid}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(reqs["results"]["pagination"]["total"], 2);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/group/participant-requests/approve",
            &[],
            Some(&json!({ "group_id": group_jid, "participants": ["628777111222"] })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/group/participant-requests/reject",
            &[],
            Some(&json!({ "group_id": group_jid, "participants": ["628777111333"] })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Group settings: name, topic, locked, announce, photo, leave
    for (path, payload) in [
        ("/group/name", json!({ "group_id": group_jid, "name": "Renamed Group" })),
        ("/group/topic", json!({ "group_id": group_jid, "topic": "New Topic" })),
        ("/group/locked", json!({ "group_id": group_jid, "locked": true })),
        ("/group/announce", json!({ "group_id": group_jid, "announce": true })),
    ] {
        let (st, _, _) = h.request_json(Method::POST, path, &[], Some(&payload)).await;
        assert_eq!(st, StatusCode::OK, "failed on {path}");
    }

    let (g_ct, g_body) = build_multipart_body(
        "GPHOTOBOUND",
        &[
            MultipartPart::Text {
                name: "group_id",
                value: &group_jid,
            },
            MultipartPart::File {
                name: "photo",
                filename: "grp.png",
                content_type: "image/png",
                bytes: b"grp-photo",
            },
        ],
    );
    let (st, _, _) = h
        .request(
            Method::POST,
            "/group/photo",
            &[(header::CONTENT_TYPE.as_str(), &g_ct)],
            Body::from(g_body),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/group/leave",
            &[],
            Some(&json!({ "group_id": group_jid })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Newsletter endpoints
    let nid = "120363000000000777@newsletter";
    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/newsletter/follow",
            &[],
            Some(&json!({ "newsletter_id": nid })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, nl_info) = h
        .request_json(
            Method::GET,
            &format!("/newsletter/info?newsletter_id={nid}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(nl_info["results"]["name"], "Rust News");

    let (st, _, nl_msgs) = h
        .request_json(
            Method::GET,
            &format!("/newsletter/messages?newsletter_id={nid}"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(nl_msgs["results"].as_array().unwrap().len(), 1);

    let (st, _, my_nls) = h
        .request_json(Method::GET, "/user/my/newsletters", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(my_nls["results"]["pagination"]["total"], 1);

    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/newsletter/unfollow",
            &[],
            Some(&json!({ "newsletter_id": nid })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // OpenAPI / Swagger UI verification
    let (st, hdrs, swagger_bytes) = h
        .request(Method::GET, "/swagger-ui/", &[], Body::empty())
        .await;
    let swagger_body = if st.is_redirection() {
        let loc = hdrs
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("/swagger-ui/index.html");
        let (st2, _, b2) = h.request(Method::GET, loc, &[], Body::empty()).await;
        assert_eq!(st2, StatusCode::OK);
        b2
    } else {
        assert_eq!(st, StatusCode::OK);
        swagger_bytes
    };
    let swagger_html = String::from_utf8_lossy(&swagger_body);
    assert!(swagger_html.to_ascii_lowercase().contains("swagger"));

    let (st, _, openapi) = h
        .request_json(Method::GET, "/openapi.json", &[], None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let paths: HashSet<&str> = openapi["paths"]
        .as_object()
        .expect("openapi paths object")
        .keys()
        .map(String::as_str)
        .collect();

    for expected in [
        "/health",
        "/app/info",
        "/app/metrics",
        "/metrics",
        "/devices",
        "/devices/{device_id}/login",
        "/devices/{device_id}/login/code",
        "/send/message",
        "/send/image",
        "/send/blasts",
        "/send/blasts/preview",
        "/send/schedules",
        "/message/{message_id}/reaction",
        "/message/{message_id}/download",
        "/user/info",
        "/chats",
        "/chat/{chat_jid}/messages",
        "/group",
        "/group/participants/export",
        "/newsletter/info",
        "/webhooks/deliveries",
        "/ws/ticket",
        "/ws",
    ] {
        assert!(paths.contains(expected), "OpenAPI spec missing path {expected}");
    }
}

#[tokio::test]
async fn idempotency_media_flags_kind_isolation_ptt_forward_force_reupload_group_read_and_remote_url() {
    let h = TestHarness::new().await;
    let mock_client = h
        .create_and_pair_device("adv-dev", "628111999000", "AdvUser")
        .await;

    // 1. Multipart idempotency hash covers filename, view_once, compress, media_duration, scheduled_at, recurrence
    let img_bytes = b"\x89PNG\r\n\x1a\nidem-img";
    let (ct1, body1) = build_multipart_body(
        "MPIDEM1",
        &[
            MultipartPart::Text { name: "phone", value: "628222333444" },
            MultipartPart::Text { name: "caption", value: "Same caption" },
            MultipartPart::Text { name: "view_once", value: "false" },
            MultipartPart::File {
                name: "image",
                filename: "a.png",
                content_type: "image/png",
                bytes: img_bytes,
            },
        ],
    );
    let (st, _, _) = h
        .request(
            Method::POST,
            "/send/image",
            &[
                (header::CONTENT_TYPE.as_str(), &ct1),
                ("Idempotency-Key", "mp-idem-key"),
            ],
            Body::from(body1),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    // Changing view_once / filename / media_duration / scheduled_at with same key -> 409 IDEMPOTENCY_KEY_REUSED
    let (ct2, body2) = build_multipart_body(
        "MPIDEM2",
        &[
            MultipartPart::Text { name: "phone", value: "628222333444" },
            MultipartPart::Text { name: "caption", value: "Same caption" },
            MultipartPart::Text { name: "view_once", value: "true" },
            MultipartPart::File {
                name: "image",
                filename: "a.png",
                content_type: "image/png",
                bytes: img_bytes,
            },
        ],
    );
    let (st, _, conflict_bytes) = h
        .request(
            Method::POST,
            "/send/image",
            &[
                (header::CONTENT_TYPE.as_str(), &ct2),
                ("Idempotency-Key", "mp-idem-key"),
            ],
            Body::from(body2),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let conflict: Value = serde_json::from_slice(&conflict_bytes).unwrap();
    assert_eq!(conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // 2. JSON MediaKind isolation: /send/image vs /send/video with identical JSON body & Idempotency-Key -> 409
    let b64_payload = base64::engine::general_purpose::STANDARD.encode(b"shared-media-bytes");
    let shared_json = json!({
        "phone": "628222333444",
        "content_base64": b64_payload
    });
    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/send/image",
            &[("Idempotency-Key", "kind-idem-key")],
            Some(&shared_json),
        )
        .await;
    assert_eq!(st, StatusCode::OK);

    let (st, _, kind_conflict) = h
        .request_json(
            Method::POST,
            "/send/video",
            &[("Idempotency-Key", "kind-idem-key")],
            Some(&shared_json),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(kind_conflict["code"], "IDEMPOTENCY_KEY_REUSED");

    // 3. Remote image_url happy path -> send_media -> download round-trip
    let remote_bytes = b"\x89PNG\r\n\x1a\nremote-fetched-image";
    let app = axum::Router::new().route(
        "/pic.png",
        axum::routing::get(|| async { ([("content-type", "image/png")], remote_bytes.to_vec()) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = stop_rx.await;
            })
            .await;
    });

    let (st, _, remote_send) = h
        .request_json(
            Method::POST,
            "/send/image",
            &[],
            Some(&json!({
                "phone": "628222333444",
                "image_url": format!("http://{addr}/pic.png"),
                "caption": "From URL"
            })),
        )
        .await;
    let _ = stop_tx.send(());
    assert_eq!(st, StatusCode::OK, "remote image_url send: {remote_send}");
    let remote_msg_id = remote_send["results"]["message_id"].as_str().unwrap();

    let (st, _, dl_remote) = h
        .request_json(
            Method::GET,
            &format!("/message/{remote_msg_id}/download"),
            &[],
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(dl_remote["results"]["data_base64"].as_str().unwrap())
            .unwrap(),
        remote_bytes
    );

    // 4. "ptt" forward + force_reupload: false (zero-download reuse) vs force_reupload: true (download + re-upload)
    let ptt_chat = "628333444555@s.whatsapp.net";
    let ptt_bytes = b"OggS-voice-note";
    MessageRepo::upsert(
        &h.pool,
        UpsertMessageParams {
            id: "PTT-SRC-1".to_string(),
            chat_jid: ptt_chat.to_string(),
            device_id: "adv-dev".to_string(),
            sender: ptt_chat.to_string(),
            sender_name: "VoicePeer".to_string(),
            content: String::new(),
            timestamp: "2026-12-16T01:00:00Z".to_string(),
            is_from_me: false,
            media_type: "ptt".to_string(),
            filename: "voice.ogg".to_string(),
            mime_type: "audio/ogg; codecs=opus".to_string(),
            url: "https://mmg.whatsapp.net/mock/ptt-1".to_string(),
            direct_path: "/v/mock/ptt-1".to_string(),
            media_key: Some(vec![7u8; 32]),
            file_sha256: Some(vec![8u8; 32]),
            file_enc_sha256: Some(vec![9u8; 32]),
            file_length: ptt_bytes.len() as i64,
            context_metadata: String::new(),
        },
    )
    .await
    .unwrap();
    // Notice we did NOT seed_media yet! force_reupload: false must succeed without download_media.
    let (st, _, fwd_reuse) = h
        .request_json(
            Method::POST,
            "/message/PTT-SRC-1/forward",
            &[],
            Some(&json!({
                "phone": ptt_chat,
                "target_phone": "628444555666",
                "force_reupload": false
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "reuse forward failed: {fwd_reuse}");
    let reused_id = fwd_reuse["results"]["message_id"].as_str().unwrap();
    let reused_rec = MessageRepo::get(&h.pool, "adv-dev", reused_id, None)
        .await
        .unwrap();
    assert_eq!(reused_rec.media_type, "ptt");
    assert_eq!(reused_rec.direct_path, "/v/mock/ptt-1");

    // Now seed media and test force_reupload: true
    mock_client
        .seed_media(
            ptt_chat,
            "PTT-SRC-1",
            DownloadedMedia {
                data: Bytes::from_static(ptt_bytes),
                mime_type: "audio/ogg; codecs=opus".to_string(),
                filename: "voice.ogg".to_string(),
                media_type: "ptt".to_string(),
            },
        )
        .await;
    let (st, _, fwd_reup) = h
        .request_json(
            Method::POST,
            "/message/PTT-SRC-1/forward",
            &[],
            Some(&json!({
                "phone": ptt_chat,
                "target_phone": "628444555666",
                "force_reupload": true
            })),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "force_reupload forward failed: {fwd_reup}");
    let sent_all = h.backend.sent_messages("adv-dev").await;
    assert!(
        sent_all
            .iter()
            .any(|m| m.message_id == fwd_reup["results"]["message_id"].as_str().unwrap()
                && m.media_bytes.as_deref() == Some(ptt_bytes)),
        "force_reupload must download and re-upload bytes"
    );

    // 5. Group message action context resolution + group read_chat (read: false & read: true)
    let grp_jid = "120363000000000999@g.us";
    for (id, sender) in [
        ("GRP-IN-1", "628111000111@s.whatsapp.net"),
        ("GRP-IN-2", "628222000222@s.whatsapp.net"),
    ] {
        h.backend
            .inject_incoming_event(
                "adv-dev",
                BackendEvent::Message(Box::new(MessageEventPayload {
                    device_id: "adv-dev".to_string(),
                    device_jid: "628111999000@s.whatsapp.net".to_string(),
                    timestamp: "2026-12-16T01:05:00Z".to_string(),
                    id: id.to_string(),
                    chat_id: grp_jid.to_string(),
                    from: sender.to_string(),
                    from_name: "Member".to_string(),
                    is_from_me: false,
                    body: "Group hi".to_string(),
                    media_type: String::new(),
                    filename: String::new(),
                    mime_type: String::new(),
                    url: String::new(),
                    direct_path: String::new(),
                    media_key: None,
                    file_sha256: None,
                    file_enc_sha256: None,
                    file_length: 0,
                    context_metadata: Value::Null,
                })),
            )
            .await
            .unwrap();
    }
    wait_until(|| async {
        MessageRepo::get(&h.pool, "adv-dev", "GRP-IN-2", Some(grp_jid))
            .await
            .is_ok()
    })
    .await;

    // React on GRP-IN-1 without explicit from_me/participant -> resolved from DB
    let (st, _, _) = h
        .request_json(
            Method::POST,
            "/message/GRP-IN-1/reaction",
            &[],
            Some(&json!({ "phone": grp_jid, "emoji": "👍" })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    let contexts = mock_client.action_contexts().await;
    assert!(
        contexts.iter().any(|(act, jid, id, from_me, part)| {
            act == "react"
                && jid == grp_jid
                && id == "GRP-IN-1"
                && !*from_me
                && part.as_deref() == Some("628111000111@s.whatsapp.net")
        }),
        "expected resolved group participant context, got {contexts:?}"
    );

    // POST /chat/{jid}/read with read: true on group -> calls set_chat_read(true) + per-sender mark_read
    let (st, _, _) = h
        .request_json(
            Method::POST,
            &format!("/chat/{grp_jid}/read"),
            &[],
            Some(&json!({ "read": true })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mock_client.chat_read_state(grp_jid).await, Some(true));
    let contexts = mock_client.action_contexts().await;
    assert!(contexts.iter().any(|(act, jid, id, _, part)| {
        act == "mark_read"
            && jid == grp_jid
            && id == "GRP-IN-1"
            && part.as_deref() == Some("628111000111@s.whatsapp.net")
    }));
    assert!(contexts.iter().any(|(act, jid, id, _, part)| {
        act == "mark_read"
            && jid == grp_jid
            && id == "GRP-IN-2"
            && part.as_deref() == Some("628222000222@s.whatsapp.net")
    }));

    // POST /chat/{jid}/read with read: false -> calls set_chat_read(false) and sets unread_count = 1
    let (st, _, _) = h
        .request_json(
            Method::POST,
            &format!("/chat/{grp_jid}/read"),
            &[],
            Some(&json!({ "read": false })),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(mock_client.chat_read_state(grp_jid).await, Some(false));
    let (st, _, chats_after_unread) = h.request_json(Method::GET, "/chats", &[], None).await;
    assert_eq!(st, StatusCode::OK);
    let grp_row = chats_after_unread["results"]["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["jid"] == grp_jid)
        .unwrap();
    assert_eq!(grp_row["unread_count"], 1);
}
