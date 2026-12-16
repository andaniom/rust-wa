mod common;

use std::collections::HashSet;

use axum::body::Body;
use axum::http::{HeaderMap, Method, StatusCode, header};
use serde_json::{Value, json};

use crate::common::{TestHarness, wait_until};

fn parse_mcp_body(headers: &HeaderMap, bytes: &[u8]) -> Value {
    let ct = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let raw = String::from_utf8_lossy(bytes);
    if ct.contains("text/event-stream") {
        let mut last_json: Option<Value> = None;
        for line in raw.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                let trimmed = data.trim();
                if !trimmed.is_empty()
                    && let Ok(val) = serde_json::from_str::<Value>(trimmed)
                {
                    last_json = Some(val);
                }
            }
        }
        last_json.unwrap_or_else(|| panic!("no JSON-RPC data line in SSE response: {raw}"))
    } else {
        serde_json::from_slice(bytes)
            .unwrap_or_else(|e| panic!("expected JSON MCP response, got '{raw}': {e}"))
    }
}

async fn mcp_post(
    h: &TestHarness,
    session_id: Option<&str>,
    payload: &Value,
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut hdrs = vec![
        ("host", "localhost"),
        ("content-type", "application/json"),
        ("accept", "application/json, text/event-stream"),
    ];
    if let Some(sid) = session_id {
        hdrs.push(("mcp-session-id", sid));
    }
    let (st, resp_hdrs, bytes) = h
        .request(
            Method::POST,
            "/mcp",
            &hdrs,
            Body::from(serde_json::to_vec(payload).unwrap()),
        )
        .await;
    (st, resp_hdrs, bytes.to_vec())
}

fn extract_tool_json(rpc_resp: &Value) -> Value {
    assert!(
        rpc_resp.get("error").is_none(),
        "unexpected MCP error: {rpc_resp}"
    );
    let result = &rpc_resp["result"];
    assert_ne!(
        result.get("isError"),
        Some(&Value::Bool(true)),
        "tool returned isError=true: {rpc_resp}"
    );
    let text = result["content"][0]["text"]
        .as_str()
        .expect("tool content[0].text");
    serde_json::from_str(text).expect("tool JSON output")
}

#[tokio::test]
async fn mcp_streamable_http_initialize_list_tools_and_call_tools() {
    let h = TestHarness::new().await;

    // 1. Initialize
    let (st, hdrs, bytes) = mcp_post(
        &h,
        None,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "rust-wa-test-client", "version": "1.0.0" }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let session_id = hdrs
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .expect("Mcp-Session-Id header")
        .to_string();
    let init_json = parse_mcp_body(&hdrs, &bytes);
    assert_eq!(init_json["result"]["serverInfo"]["name"], "rust-wa");

    // 2. notifications/initialized
    let (st, _, _) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }),
    )
    .await;
    assert!(st.is_success());

    // 3. tools/list -> verify all 9 tools
    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list",
            "params": {}
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let tools_json = parse_mcp_body(&hdrs, &bytes);
    let tool_names: HashSet<&str> = tools_json["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();

    for expected in [
        "whatsapp_app",
        "whatsapp_send",
        "whatsapp_schedule",
        "whatsapp_blast",
        "whatsapp_message",
        "whatsapp_chat",
        "whatsapp_group",
        "whatsapp_user",
        "whatsapp_newsletter",
    ] {
        assert!(tool_names.contains(expected), "missing MCP tool {expected}");
    }

    // 4. Call whatsapp_app: create_device, list_devices, status
    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_app",
                "arguments": {
                    "action": "create_device",
                    "device_id": "mcp-dev",
                    "display_name": "MCP Device"
                }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let created = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(created["device_id"], "mcp-dev");

    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_app",
                "arguments": { "action": "list_devices" }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let listed = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(listed.as_array().unwrap().len(), 1);

    // Pair device via MockWhatsAppBackend so send/chat/group succeed
    h.backend
        .simulate_qr_scan("mcp-dev", "628111000555", "MCP User")
        .await
        .unwrap();
    wait_until(|| async {
        h.device_manager
            .get_device("mcp-dev")
            .await
            .map(|d| d.is_logged_in)
            .unwrap_or(false)
    })
    .await;

    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_app",
                "arguments": { "action": "status", "device_id": "mcp-dev" }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let status_res = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(status_res["status"]["is_logged_in"], true);

    // 5. Call whatsapp_send (text)
    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_send",
                "arguments": {
                    "type": "text",
                    "device_id": "mcp-dev",
                    "phone": "628222333444",
                    "message": "Hello from MCP!"
                }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let send_res = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(send_res["status"], "sent");
    assert_eq!(send_res["chat_jid"], "628222333444@s.whatsapp.net");

    // 6. Call whatsapp_chat (list_chats & get_messages)
    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_chat",
                "arguments": { "action": "list_chats", "device_id": "mcp-dev" }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let chats = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(chats["pagination"]["total"], 1);

    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 8,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_chat",
                "arguments": {
                    "action": "get_messages",
                    "device_id": "mcp-dev",
                    "chat_jid": "628222333444@s.whatsapp.net"
                }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let msgs = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(msgs["pagination"]["total"], 1);
    assert_eq!(msgs["data"][0]["content"], "Hello from MCP!");

    // 7. Call whatsapp_group (create & list)
    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 9,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_group",
                "arguments": {
                    "action": "create",
                    "device_id": "mcp-dev",
                    "title": "MCP Group",
                    "participants": ["628222333444"]
                }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let grp = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(grp["name"], "MCP Group");

    let (st, hdrs, bytes) = mcp_post(
        &h,
        Some(&session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "whatsapp_group",
                "arguments": { "action": "list", "device_id": "mcp-dev" }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let grp_list = extract_tool_json(&parse_mcp_body(&hdrs, &bytes));
    assert_eq!(grp_list.as_array().unwrap().len(), 1);
}

async fn mcp_call_tool(
    h: &TestHarness,
    session_id: &str,
    id: u64,
    name: &str,
    arguments: Value,
) -> Value {
    let (st, hdrs, bytes) = mcp_post(
        h,
        Some(session_id),
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "HTTP error on {name}: {arguments}");
    parse_mcp_body(&hdrs, &bytes)
}

fn assert_mcp_invalid_params(rpc_resp: &Value, context: &str) {
    let has_err = rpc_resp.get("error").is_some()
        || rpc_resp["result"].get("isError") == Some(&Value::Bool(true));
    assert!(
        has_err,
        "expected MCP error for {context}, got: {rpc_resp}"
    );
}

#[tokio::test]
async fn mcp_all_nine_tools_parity_and_validation() {
    use base64::Engine as _;
    use rust_wa_core::db::messages::{MessageRepo, UpsertMessageParams};
    use rust_wa_core::domain::{
        AvatarResult, BusinessProfileResult, ContactEntry, JoinRequestEntry, NewsletterInfoResult,
        NewsletterMessageResult,
    };

    let h = TestHarness::new().await;

    // Initialize MCP session
    let (st, hdrs, _) = mcp_post(
        &h,
        None,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": { "name": "mcp-parity-test", "version": "1.0.0" }
            }
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let sid = hdrs
        .get("mcp-session-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let _ = mcp_post(
        &h,
        Some(&sid),
        &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
    )
    .await;

    // 1. whatsapp_app: create_device (with webhook_events/headers), get_device, patch_device_webhook, get_device_webhook, webhook_deliveries, webhook_test, webhook_replay, delete_device
    let res = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            2,
            "whatsapp_app",
            json!({
                "action": "create_device",
                "device_id": "mcp-all",
                "display_name": "MCP All",
                "webhook_events": ["message"],
                "webhook_headers": { "X-Mcp-Hdr": "v1" },
                "webhook_insecure_skip_verify": true
            }),
        )
        .await,
    );
    assert_eq!(res["device_id"], "mcp-all");

    let got = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            3,
            "whatsapp_app",
            json!({ "action": "get_device", "device_id": "mcp-all" }),
        )
        .await,
    );
    assert_eq!(got["display_name"], "MCP All");

    let wh_cfg = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            4,
            "whatsapp_app",
            json!({
                "action": "get_device_webhook",
                "device_id": "mcp-all"
            }),
        )
        .await,
    );
    assert_eq!(wh_cfg["webhook_events"], json!(["message"]));
    assert_eq!(wh_cfg["webhook_header_names"], json!(["X-Mcp-Hdr"]));
    assert_eq!(wh_cfg["webhook_insecure_skip_verify"], true);

    let patched_wh = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            5,
            "whatsapp_app",
            json!({
                "action": "patch_device_webhook",
                "device_id": "mcp-all",
                "webhook_url": "http://127.0.0.1:1/unreachable",
                "webhook_secret": "s3cr3t"
            }),
        )
        .await,
    );
    assert_eq!(patched_wh["webhook_secret_set"], true);

    let wh_test = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            6,
            "whatsapp_app",
            json!({ "action": "webhook_test", "device_id": "mcp-all" }),
        )
        .await,
    );
    let deliv_id = wh_test["id"].as_str().unwrap().to_string();

    let dels = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            7,
            "whatsapp_app",
            json!({ "action": "webhook_deliveries", "device_id": "mcp-all" }),
        )
        .await,
    );
    assert!(dels["pagination"]["total"].as_i64().unwrap() >= 1);

    let replayed = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            8,
            "whatsapp_app",
            json!({ "action": "webhook_replay", "delivery_id": deliv_id }),
        )
        .await,
    );
    assert_eq!(replayed["id"], deliv_id);

    // Pair mcp-all
    h.backend
        .simulate_qr_scan("mcp-all", "628111000777", "MCP All")
        .await
        .unwrap();
    wait_until(|| async {
        h.device_manager
            .get_device("mcp-all")
            .await
            .map(|d| d.is_logged_in)
            .unwrap_or(false)
    })
    .await;
    let mock_client = h.backend.get_device("mcp-all").await.unwrap();

    // 2. whatsapp_send: validation + presence/chat_presence + idempotency + media + interactive cards + scheduled
    let bad_sched_pres = mcp_call_tool(
        &h,
        &sid,
        9,
        "whatsapp_send",
        json!({
            "type": "presence",
            "device_id": "mcp-all",
            "action": "Available",
            "scheduled_at": "2099-01-01T00:00:00Z"
        }),
    )
    .await;
    assert_mcp_invalid_params(&bad_sched_pres, "scheduled presence");

    let ok_pres = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            10,
            "whatsapp_send",
            json!({
                "type": "presence",
                "device_id": "mcp-all",
                "action": "Available"
            }),
        )
        .await,
    );
    assert_eq!(ok_pres["available"], true);

    let ok_cpres = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            11,
            "whatsapp_send",
            json!({
                "type": "chat_presence",
                "device_id": "mcp-all",
                "phone": "628222000111",
                "action": "Start"
            }),
        )
        .await,
    );
    assert_eq!(ok_cpres["status"], "ok");

    let empty_media = mcp_call_tool(
        &h,
        &sid,
        12,
        "whatsapp_send",
        json!({
            "type": "image",
            "device_id": "mcp-all",
            "phone": "628222000111",
            "content_base64": ""
        }),
    )
    .await;
    assert_mcp_invalid_params(&empty_media, "empty immediate media");

    let bad_sched_media = mcp_call_tool(
        &h,
        &sid,
        13,
        "whatsapp_send",
        json!({
            "type": "image",
            "device_id": "mcp-all",
            "phone": "628222000111",
            "scheduled_at": "2099-01-01T00:00:00"
        }),
    )
    .await;
    assert_mcp_invalid_params(&bad_sched_media, "scheduled media without url/base64");

    let bad_sched_poll = mcp_call_tool(
        &h,
        &sid,
        14,
        "whatsapp_send",
        json!({
            "type": "poll",
            "device_id": "mcp-all",
            "phone": "628222000111",
            "question": "Only one?",
            "options": ["One"],
            "scheduled_at": "2099-01-01T00:00:00"
        }),
    )
    .await;
    assert_mcp_invalid_params(&bad_sched_poll, "scheduled poll < 2 options");

    let img_b64 = base64::engine::general_purpose::STANDARD.encode(b"\x89PNG\r\n\x1a\nmcp-img");
    let media_sent = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            15,
            "whatsapp_send",
            json!({
                "type": "image",
                "device_id": "mcp-all",
                "phone": "628222000111",
                "content_base64": img_b64,
                "caption": "MCP pic",
                "reply_message_id": "ORIG-1",
                "media_duration": 15,
                "idempotency_key": "mcp-send-1"
            }),
        )
        .await,
    );
    let media_msg_id = media_sent["message_id"].as_str().unwrap().to_string();

    // Replay same idempotency_key -> identical message_id
    let media_replay = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            16,
            "whatsapp_send",
            json!({
                "type": "image",
                "device_id": "mcp-all",
                "phone": "628222000111",
                "content_base64": img_b64,
                "caption": "MCP pic",
                "reply_message_id": "ORIG-1",
                "media_duration": 15,
                "idempotency_key": "mcp-send-1"
            }),
        )
        .await,
    );
    assert_eq!(media_replay["message_id"], media_msg_id);

    // Interactive with cards
    let inter = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            17,
            "whatsapp_send",
            json!({
                "type": "interactive",
                "device_id": "mcp-all",
                "phone": "628222000111",
                "message": "Carousel",
                "cards": [{ "title": "Card 1", "image_url": "https://example.com/c.png", "buttons": [{ "id": "c1", "title": "Buy" }] }]
            }),
        )
        .await,
    );
    assert_eq!(inter["status"], "sent");

    // 3. whatsapp_schedule: create via whatsapp_send, then list, get, pause, resume, cancel
    let sched_created = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            18,
            "whatsapp_send",
            json!({
                "type": "text",
                "device_id": "mcp-all",
                "phone": "628222000111",
                "message": "Weekly MCP",
                "scheduled_at": "2099-01-01T10:00:00",
                "timezone": "UTC",
                "recurrence": "weekly",
                "weekdays": [1, 3],
                "end_at": "2099-12-31T10:00:00",
                "occurrence_limit": 5
            }),
        )
        .await,
    );
    let sched_id = sched_created["schedule_id"].as_str().unwrap().to_string();

    for (id, act) in [(19, "list"), (20, "get"), (21, "pause"), (22, "resume"), (23, "cancel")] {
        let args = if act == "list" {
            json!({ "action": act, "device_id": "mcp-all" })
        } else {
            json!({ "action": act, "device_id": "mcp-all", "schedule_id": sched_id })
        };
        let out = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_schedule", args).await);
        if act == "cancel" {
            assert_eq!(out["status"], "cancelled");
        }
    }

    // 4. whatsapp_blast: preview, create, list, get, recipients, pause, resume, cancel
    let csv = "phone,name\n628333000111,Zoe\n628333000222,Max\n";
    let b_prev = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            24,
            "whatsapp_blast",
            json!({
                "action": "preview",
                "device_id": "mcp-all",
                "recipients_csv": csv,
                "message_type": "text",
                "template": "Hi {{name}}"
            }),
        )
        .await,
    );
    let sender_ref = b_prev["sender_ref"].as_str().unwrap().to_string();

    let b_created = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            25,
            "whatsapp_blast",
            json!({
                "action": "create",
                "device_id": "mcp-all",
                "recipients_csv": csv,
                "name": "MCP Blast",
                "message_type": "text",
                "template": "Hi {{name}}",
                "interval_seconds": 2,
                "sender_ref": sender_ref
            }),
        )
        .await,
    );
    let blast_id = b_created["id"].as_str().unwrap().to_string();

    for (id, act) in [
        (26, "list"),
        (27, "get"),
        (28, "recipients"),
        (29, "pause"),
        (30, "resume"),
        (31, "cancel"),
    ] {
        let args = if act == "list" {
            json!({ "action": act, "device_id": "mcp-all" })
        } else {
            json!({ "action": act, "device_id": "mcp-all", "blast_id": blast_id })
        };
        let out = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_blast", args).await);
        if act == "cancel" {
            assert_eq!(out["status"], "cancelled");
        }
    }

    // 5. whatsapp_message: download (increments media_downloads_total), react, edit, read, played, star, unstar, pin, unpin, forward (ptt + force_reupload), revoke, delete
    let dl_before = h
        .state
        .metrics
        .media_downloads_total
        .load(std::sync::atomic::Ordering::Relaxed);
    let dl_res = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            32,
            "whatsapp_message",
            json!({
                "action": "download",
                "device_id": "mcp-all",
                "message_id": media_msg_id
            }),
        )
        .await,
    );
    assert_eq!(
        dl_res["data_base64"].as_str().unwrap(),
        img_b64
    );
    let dl_after = h
        .state
        .metrics
        .media_downloads_total
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(dl_after, dl_before + 1);

    // Seed a ptt message with CDN metadata and forward via MCP
    MessageRepo::upsert(
        &h.pool,
        UpsertMessageParams {
            id: "MCP-PTT-1".to_string(),
            chat_jid: "628222000111@s.whatsapp.net".to_string(),
            device_id: "mcp-all".to_string(),
            sender: "628222000111@s.whatsapp.net".to_string(),
            sender_name: "Peer".to_string(),
            content: String::new(),
            timestamp: "2026-12-16T01:00:00Z".to_string(),
            is_from_me: false,
            media_type: "ptt".to_string(),
            filename: "v.ogg".to_string(),
            mime_type: "audio/ogg; codecs=opus".to_string(),
            url: "https://mmg.whatsapp.net/mock/mcp-ptt".to_string(),
            direct_path: "/v/mock/mcp-ptt".to_string(),
            media_key: Some(vec![2u8; 32]),
            file_sha256: Some(vec![3u8; 32]),
            file_enc_sha256: Some(vec![4u8; 32]),
            file_length: 12,
            context_metadata: String::new(),
        },
    )
    .await
    .unwrap();
    let ptt_fwd = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            33,
            "whatsapp_message",
            json!({
                "action": "forward",
                "device_id": "mcp-all",
                "message_id": "MCP-PTT-1",
                "target_phone": "628999000999",
                "force_reupload": false
            }),
        )
        .await,
    );
    assert_eq!(ptt_fwd["status"], "sent");

    for (id, act, extra) in [
        (34, "react", json!({ "emoji": "🔥" })),
        (35, "read", json!({})),
        (36, "played", json!({})),
        (37, "star", json!({})),
        (38, "unstar", json!({})),
        (39, "pin", json!({ "duration": 86400 })),
        (40, "unpin", json!({})),
        (41, "revoke", json!({})),
        (42, "delete", json!({})),
    ] {
        let mut args = json!({
            "action": act,
            "device_id": "mcp-all",
            "message_id": media_msg_id,
            "phone": "628222000111"
        });
        if let Some(obj) = extra.as_object() {
            for (k, v) in obj {
                args[k] = v.clone();
            }
        }
        let _ = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_message", args).await);
    }

    // 6. whatsapp_chat: read, unread, set_disappearing (valid + invalid), archive, unarchive, pin, unpin, request_history, get_messages (filters), list_contacts
    let bad_dis = mcp_call_tool(
        &h,
        &sid,
        43,
        "whatsapp_chat",
        json!({
            "action": "set_disappearing",
            "device_id": "mcp-all",
            "chat_jid": "628222000111@s.whatsapp.net",
            "timer_seconds": 123
        }),
    )
    .await;
    assert_mcp_invalid_params(&bad_dis, "invalid disappearing timer 123");

    for (id, args) in [
        (44, json!({ "action": "set_disappearing", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net", "timer_seconds": 86400 })),
        (45, json!({ "action": "read", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net" })),
        (46, json!({ "action": "unread", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net" })),
        (47, json!({ "action": "archive", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net" })),
        (48, json!({ "action": "unarchive", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net" })),
        (49, json!({ "action": "pin", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net" })),
        (50, json!({ "action": "unpin", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net" })),
        (51, json!({ "action": "request_history", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net", "oldest_from_me": true, "count": 10 })),
        (52, json!({ "action": "get_messages", "device_id": "mcp-all", "chat_jid": "628222000111@s.whatsapp.net", "is_from_me": false })),
        (53, json!({ "action": "list_contacts", "device_id": "mcp-all" })),
    ] {
        let _ = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_chat", args).await);
    }
    assert_eq!(
        mock_client
            .chat_read_state("628222000111@s.whatsapp.net")
            .await,
        Some(false)
    );

    // 7. whatsapp_group: set_photo, export_participants, empty participants error, etc.
    let grp = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            54,
            "whatsapp_group",
            json!({
                "action": "create",
                "device_id": "mcp-all",
                "title": "  Trimmed MCP Group  ",
                "participants": ["628222000111"]
            }),
        )
        .await,
    );
    assert_eq!(grp["name"], "Trimmed MCP Group");
    let gid = grp["jid"].as_str().unwrap().to_string();

    let empty_parts = mcp_call_tool(
        &h,
        &sid,
        55,
        "whatsapp_group",
        json!({
            "action": "add_participants",
            "device_id": "mcp-all",
            "group_id": gid,
            "participants": []
        }),
    )
    .await;
    assert_mcp_invalid_params(&empty_parts, "empty participants");

    let g_photo = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            56,
            "whatsapp_group",
            json!({
                "action": "set_photo",
                "device_id": "mcp-all",
                "group_id": gid,
                "photo_base64": img_b64
            }),
        )
        .await,
    );
    assert_eq!(g_photo["group_id"], gid);

    let g_csv = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            57,
            "whatsapp_group",
            json!({
                "action": "export_participants",
                "device_id": "mcp-all",
                "group_id": gid
            }),
        )
        .await,
    );
    assert!(g_csv["csv"].as_str().unwrap().contains("jid,is_admin"));

    mock_client
        .seed_join_request(
            &gid,
            JoinRequestEntry {
                jid: "628444000111@s.whatsapp.net".to_string(),
                requested_at: "2026-12-16T01:00:00Z".to_string(),
            },
        )
        .await;
    for (id, args) in [
        (58, json!({ "action": "info", "device_id": "mcp-all", "group_id": gid })),
        (59, json!({ "action": "add_participants", "device_id": "mcp-all", "group_id": gid, "participants": ["628333000111"] })),
        (60, json!({ "action": "promote", "device_id": "mcp-all", "group_id": gid, "participants": ["628333000111"] })),
        (61, json!({ "action": "demote", "device_id": "mcp-all", "group_id": gid, "participants": ["628333000111"] })),
        (62, json!({ "action": "remove_participants", "device_id": "mcp-all", "group_id": gid, "participants": ["628333000111"] })),
        (63, json!({ "action": "set_name", "device_id": "mcp-all", "group_id": gid, "name": "Renamed" })),
        (64, json!({ "action": "set_topic", "device_id": "mcp-all", "group_id": gid, "topic": "Topic" })),
        (65, json!({ "action": "set_locked", "device_id": "mcp-all", "group_id": gid, "locked": true })),
        (66, json!({ "action": "set_announce", "device_id": "mcp-all", "group_id": gid, "announce": true })),
        (67, json!({ "action": "invite_link", "device_id": "mcp-all", "group_id": gid })),
        (68, json!({ "action": "list_requests", "device_id": "mcp-all", "group_id": gid })),
        (69, json!({ "action": "approve_requests", "device_id": "mcp-all", "group_id": gid, "participants": ["628444000111"] })),
        (70, json!({ "action": "leave", "device_id": "mcp-all", "group_id": gid })),
    ] {
        let _ = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_group", args).await);
    }

    // 8. whatsapp_user: all actions incl set_avatar, check validation, is_community
    mock_client
        .seed_contact(ContactEntry {
            jid: "628555000111@s.whatsapp.net".to_string(),
            name: Some("User555".to_string()),
            push_name: Some("U555".to_string()),
            phone: Some("628555000111".to_string()),
        })
        .await;
    mock_client
        .seed_avatar(
            "628555000111",
            Some(AvatarResult {
                url: "https://example.com/av.jpg".to_string(),
                id: "av1".to_string(),
                avatar_type: "full".to_string(),
            }),
            false,
        )
        .await;
    mock_client
        .seed_business_profile(BusinessProfileResult {
            jid: "628555000111@s.whatsapp.net".to_string(),
            address: None,
            description: Some("Biz".to_string()),
            email: None,
            website: None,
            category: None,
        })
        .await;

    let bad_chk = mcp_call_tool(
        &h,
        &sid,
        71,
        "whatsapp_user",
        json!({ "action": "check", "device_id": "mcp-all", "phone": " , " }),
    )
    .await;
    assert_mcp_invalid_params(&bad_chk, "empty check phones");

    for (id, args) in [
        (72, json!({ "action": "info", "device_id": "mcp-all", "phone": "628555000111" })),
        (73, json!({ "action": "avatar", "device_id": "mcp-all", "phone": "628555000111", "is_community": true })),
        (74, json!({ "action": "set_avatar", "device_id": "mcp-all", "content_base64": img_b64 })),
        (75, json!({ "action": "check", "device_id": "mcp-all", "phone": "628555000111" })),
        (76, json!({ "action": "privacy", "device_id": "mcp-all" })),
        (77, json!({ "action": "block", "device_id": "mcp-all", "phone": "628555000111" })),
        (78, json!({ "action": "blocklist", "device_id": "mcp-all" })),
        (79, json!({ "action": "unblock", "device_id": "mcp-all", "phone": "628555000111" })),
        (80, json!({ "action": "set_pushname", "device_id": "mcp-all", "push_name": "NewMCP" })),
        (81, json!({ "action": "business_profile", "device_id": "mcp-all", "phone": "628555000111" })),
        (82, json!({ "action": "subscribe_presence", "device_id": "mcp-all", "phone": "628555000111" })),
    ] {
        let _ = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_user", args).await);
    }

    // 9. whatsapp_newsletter: list, info, follow, messages, unfollow
    let nid = "120363000000000888@newsletter";
    mock_client
        .seed_newsletter(
            NewsletterInfoResult {
                jid: nid.to_string(),
                name: "MCP News".to_string(),
                description: None,
                subscriber_count: 10,
                verification: None,
                invite_code: Some("mcp-news".to_string()),
                state: Some("active".to_string()),
                role: Some("subscriber".to_string()),
            },
            false,
            vec![NewsletterMessageResult {
                server_id: 1,
                timestamp: "2026-12-16T01:00:00Z".to_string(),
                views: 5,
                message_type: "text".to_string(),
                reactions_count: 0,
                text: Some("Hi".to_string()),
            }],
        )
        .await;

    for (id, args) in [
        (83, json!({ "action": "follow", "device_id": "mcp-all", "newsletter_id": nid })),
        (84, json!({ "action": "list", "device_id": "mcp-all" })),
        (85, json!({ "action": "info", "device_id": "mcp-all", "newsletter_id": nid })),
        (86, json!({ "action": "messages", "device_id": "mcp-all", "newsletter_id": nid })),
        (87, json!({ "action": "unfollow", "device_id": "mcp-all", "newsletter_id": nid })),
    ] {
        let _ = extract_tool_json(&mcp_call_tool(&h, &sid, id, "whatsapp_newsletter", args).await);
    }

    // Finally delete_device via whatsapp_app
    let deleted = extract_tool_json(
        &mcp_call_tool(
            &h,
            &sid,
            88,
            "whatsapp_app",
            json!({ "action": "delete_device", "device_id": "mcp-all" }),
        )
        .await,
    );
    assert_eq!(deleted["deleted"], true);
}
