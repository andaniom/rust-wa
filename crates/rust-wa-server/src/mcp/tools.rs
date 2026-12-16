use std::collections::BTreeMap;

use base64::Engine;
use bytes::Bytes;
use chrono::{Datelike, SecondsFormat};
use rmcp::ErrorData as McpError;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, tool, tool_handler, tool_router};
use rust_wa_core::db::blasts::BlastRepo;
use rust_wa_core::db::chats::ChatRepo;
use rust_wa_core::db::idempotency::{IdempotencyRepo, IdempotencyReserveResult};
use rust_wa_core::db::messages::{
    MessageRepo, RecordEditParams, UpsertMessageParams, UpsertReactionParams,
};
use rust_wa_core::db::pool::now_rfc3339;
use rust_wa_core::db::schedules::ScheduleRepo;
use rust_wa_core::db::webhooks::WebhookRepo;
use rust_wa_core::domain::{
    BlastListFilter, BlastMessageType, BlastPreviewResult, ChatListFilter, ChatMessagesFilter,
    ChatPresenceAction, CreateBlastInput, CreateDeviceRequest, CreateScheduleInput,
    InteractiveButton, InteractiveCard, MediaDownloadRef, MediaKind, MessageTargetContext,
    ParticipantAction, ScheduleListFilter, ScheduleRecurrence, SendContactCmd, SendInteractiveCmd,
    SendLinkCmd, SendLocationCmd, SendMediaCmd, SendMessageOutcome, SendPollCmd, SendTextCmd,
    UpdateDeviceWebhookRequest, UploadedMediaMetadata, WebhookDeliveryFilter, WebhookTestRequest,
    is_group_jid, normalize_jid, sha256_hex,
};
use rust_wa_core::error::AppError;
use rust_wa_core::ssrf::validate_outbound_url;
use rust_wa_workers::{
    BlastAsset, ScheduledMediaPayload, ScheduledTextPayload, compute_device_sender_ref,
    device_account_key, parse_and_render_blast_csv, parse_scheduled_at_utc, parse_timezone,
    verify_sender_ref,
};
use serde::Serialize;
use sqlx::SqlitePool;
use uuid::Uuid;

use crate::api::middleware::fetch_remote_media;
use crate::api::routes::group::sanitize_csv_cell;
use crate::mcp::schemas::{
    WhatsAppAppInput, WhatsAppBlastInput, WhatsAppChatInput, WhatsAppGroupInput,
    WhatsAppMessageInput, WhatsAppNewsletterInput, WhatsAppScheduleInput, WhatsAppSendInput,
    WhatsAppUserInput,
};
use crate::state::AppState;

#[derive(Clone)]
pub struct WhatsAppMcpServer {
    state: AppState,
    tool_router: ToolRouter<Self>,
}

fn app_err_to_mcp(err: AppError) -> McpError {
    match err {
        AppError::InvalidRequest(_)
        | AppError::DeviceIdRequired
        | AppError::IdempotencyKeyReused
        | AppError::PayloadTooLarge(_) => McpError::invalid_params(err.to_string(), None),
        AppError::NotFound(_) | AppError::DeviceNotFound(_) | AppError::AvatarNotSet => {
            McpError::invalid_params(err.to_string(), None)
        }
        other => McpError::internal_error(other.to_string(), None),
    }
}

fn json_tool_result<T: Serialize>(value: T) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string_pretty(&value)
        .map_err(|e| McpError::internal_error(format!("json serialization error: {e}"), None))?;
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

fn require_str<'a>(opt: &'a Option<String>, name: &str) -> Result<&'a str, McpError> {
    opt.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| McpError::invalid_params(format!("'{name}' parameter is required"), None))
}

fn default_mime_for_kind(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "image/jpeg",
        MediaKind::Video => "video/mp4",
        MediaKind::Audio => "audio/ogg; codecs=opus",
        MediaKind::File => "application/octet-stream",
        MediaKind::Sticker => "image/webp",
    }
}

struct ExtractedMediaFields {
    url: String,
    direct_path: String,
    media_key: Option<Vec<u8>>,
    file_sha256: Option<Vec<u8>>,
    file_enc_sha256: Option<Vec<u8>>,
    file_length: i64,
}

fn media_fields_from_outcome(
    outcome: &SendMessageOutcome,
    fallback_len: i64,
) -> ExtractedMediaFields {
    if let Some(ref m) = outcome.media {
        ExtractedMediaFields {
            url: m.url.clone(),
            direct_path: m.direct_path.clone(),
            media_key: (!m.media_key.is_empty()).then(|| m.media_key.clone()),
            file_sha256: (!m.file_sha256.is_empty()).then(|| m.file_sha256.clone()),
            file_enc_sha256: (!m.file_enc_sha256.is_empty()).then(|| m.file_enc_sha256.clone()),
            file_length: if m.file_length > 0 {
                m.file_length
            } else {
                fallback_len
            },
        }
    } else {
        ExtractedMediaFields {
            url: String::new(),
            direct_path: String::new(),
            media_key: None,
            file_sha256: None,
            file_enc_sha256: None,
            file_length: fallback_len,
        }
    }
}

async fn resolve_target_context(
    pool: &SqlitePool,
    device_id: &str,
    chat_jid: &str,
    message_id: &str,
    req_from_me: Option<bool>,
    req_participant: Option<String>,
    default_from_me: bool,
) -> MessageTargetContext {
    let explicit_participant = req_participant
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|p| normalize_jid(&p).unwrap_or(p));

    let stored = if req_from_me.is_none() || explicit_participant.is_none() {
        MessageRepo::get(pool, device_id, message_id, Some(chat_jid))
            .await
            .ok()
    } else {
        None
    };

    let from_me = req_from_me.unwrap_or_else(|| {
        stored
            .as_ref()
            .map(|m| m.is_from_me)
            .unwrap_or(default_from_me)
    });

    let participant = explicit_participant.or_else(|| {
        stored.and_then(|m| (!m.is_from_me && is_group_jid(chat_jid)).then_some(m.sender))
    });

    MessageTargetContext {
        from_me,
        participant,
    }
}

#[tool_router]
impl WhatsAppMcpServer {
    pub fn new(state: AppState) -> Self {
        Self {
            state,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(
        name = "whatsapp_app",
        description = "Manage WhatsApp device slots, authentication, device webhook configuration, and webhook deliveries (status, login_qr, login_code, logout, reconnect, list_devices, create_device, get_device, delete_device, get_device_webhook, patch_device_webhook, webhook_deliveries, webhook_test, webhook_replay)"
    )]
    pub async fn whatsapp_app(
        &self,
        Parameters(input): Parameters<WhatsAppAppInput>,
    ) -> Result<CallToolResult, McpError> {
        let action = input.action.trim().to_ascii_lowercase();
        match action.as_str() {
            "list_devices" => {
                let devices = self
                    .state
                    .device_manager
                    .list_devices()
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(devices)
            }
            "create_device" => {
                let created = self
                    .state
                    .device_manager
                    .create_device(CreateDeviceRequest {
                        device_id: input.device_id,
                        display_name: input.display_name,
                        webhook_url: input.webhook_url,
                        webhook_secret: input.webhook_secret,
                        webhook_events: input.webhook_events,
                        webhook_headers: input.webhook_headers,
                        webhook_insecure_skip_verify: input.webhook_insecure_skip_verify,
                        ..Default::default()
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(created)
            }
            "get_device" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let info = self
                    .state
                    .device_manager
                    .get_device(&record.device_id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(info)
            }
            "delete_device" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                self.state
                    .device_manager
                    .delete_device(&record.device_id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(
                    serde_json::json!({ "deleted": true, "device_id": record.device_id }),
                )
            }
            "get_device_webhook" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let cfg = self
                    .state
                    .device_manager
                    .get_webhook_config(&record.device_id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(cfg)
            }
            "patch_device_webhook" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let cfg = self
                    .state
                    .device_manager
                    .update_webhook_config(
                        &record.device_id,
                        UpdateDeviceWebhookRequest {
                            webhook_url: input.webhook_url,
                            webhook_secret: input.webhook_secret,
                            webhook_events: input.webhook_events,
                            webhook_headers: input.webhook_headers,
                            webhook_insecure_skip_verify: input.webhook_insecure_skip_verify,
                        },
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(cfg)
            }
            "webhook_deliveries" => {
                let page = WebhookRepo::list(
                    &self.state.pool,
                    &WebhookDeliveryFilter {
                        device_id: input.device_id,
                        status: input.status,
                        limit: input.limit,
                        offset: input.offset,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(page)
            }
            "webhook_test" => {
                let rec = self
                    .state
                    .webhook_dispatcher
                    .dispatch_test_webhook(
                        input.device_id.as_deref(),
                        WebhookTestRequest {
                            url: input.url,
                            secret: input.webhook_secret,
                        },
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(rec)
            }
            "webhook_replay" => {
                let id = require_str(&input.delivery_id, "delivery_id")?;
                let rec = self
                    .state
                    .webhook_dispatcher
                    .replay_delivery(id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(rec)
            }
            "status" => {
                let (record, client) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let snap = client.status().await;
                json_tool_result(serde_json::json!({
                    "device_id": record.device_id,
                    "status": snap
                }))
            }
            "login_qr" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let qr = self
                    .state
                    .device_manager
                    .login_qr(&record.device_id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(qr)
            }
            "login_code" => {
                let phone = require_str(&input.phone, "phone")?;
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let pair_code = self
                    .state
                    .device_manager
                    .login_with_code(&record.device_id, phone)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({
                    "device_id": record.device_id,
                    "pair_code": pair_code
                }))
            }
            "logout" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                self.state
                    .device_manager
                    .logout_device(&record.device_id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "logged_out": true, "device_id": record.device_id }))
            }
            "reconnect" => {
                let (record, _) = self
                    .state
                    .device_manager
                    .resolve_device_with_record(input.device_id.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                let snap = self
                    .state
                    .device_manager
                    .reconnect_device(&record.device_id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(snap)
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_app action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_send",
        description = "Send text, media (image, video, audio, document, sticker), location, contact, poll, link, interactive messages, or presence updates (with optional scheduling and idempotency)"
    )]
    pub async fn whatsapp_send(
        &self,
        Parameters(input): Parameters<WhatsAppSendInput>,
    ) -> Result<CallToolResult, McpError> {
        let (record, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;
        let snap = client.status().await;
        let send_type = input.send_type.trim().to_ascii_lowercase();
        let has_scheduled_at = input
            .scheduled_at
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());

        if send_type == "presence" {
            if has_scheduled_at {
                return Err(McpError::invalid_params(
                    "presence cannot be scheduled with scheduled_at",
                    None,
                ));
            }
            let act = input
                .action
                .as_deref()
                .unwrap_or("available")
                .trim()
                .to_ascii_lowercase();
            let available = match act.as_str() {
                "available" => true,
                "unavailable" => false,
                _ => {
                    return Err(McpError::invalid_params(
                        "presence action must be 'available' or 'unavailable'",
                        None,
                    ));
                }
            };
            client
                .send_presence(available)
                .await
                .map_err(app_err_to_mcp)?;
            return json_tool_result(serde_json::json!({ "status": "ok", "available": available }));
        }

        let phone_raw = require_str(&input.phone, "phone")?;
        let recipient = normalize_jid(phone_raw).map_err(app_err_to_mcp)?;

        if send_type == "chat_presence" {
            if has_scheduled_at {
                return Err(McpError::invalid_params(
                    "chat_presence cannot be scheduled with scheduled_at",
                    None,
                ));
            }
            let act_str = input
                .action
                .as_deref()
                .unwrap_or("start")
                .trim()
                .to_ascii_lowercase();
            let act = match act_str.as_str() {
                "start" => ChatPresenceAction::Start,
                "stop" => ChatPresenceAction::Stop,
                _ => {
                    return Err(McpError::invalid_params(
                        "chat_presence action must be 'start' or 'stop'",
                        None,
                    ));
                }
            };
            client
                .send_chat_presence(&recipient, act)
                .await
                .map_err(app_err_to_mcp)?;
            return json_tool_result(serde_json::json!({ "status": "ok", "chat_jid": recipient }));
        }

        let idempotency_key = input
            .idempotency_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let idemp_scope = format!("mcp_send:{}", record.device_id);
        let mut active_idemp: Option<(String, String)> = None;

        if let Some(ref key) = idempotency_key {
            let payload_bytes = serde_json::to_vec(&input).unwrap_or_default();
            let target_hash = sha256_hex(&payload_bytes);
            match IdempotencyRepo::check_and_reserve(
                &self.state.pool,
                &idemp_scope,
                key,
                &target_hash,
                86_400,
            )
            .await
            .map_err(app_err_to_mcp)?
            {
                IdempotencyReserveResult::Acquired => {
                    active_idemp = Some((idemp_scope.clone(), key.clone()));
                }
                IdempotencyReserveResult::Replay(cached_json) => {
                    return Ok(CallToolResult::success(vec![ContentBlock::text(cached_json)]));
                }
                IdempotencyReserveResult::InFlight => {
                    return Err(McpError::invalid_params(
                        "request with this idempotency_key is already in progress",
                        None,
                    ));
                }
            }
        }

        let exec_res = self
            .execute_whatsapp_send(input, record.device_id, snap.jid, snap.push_name, client, recipient, idempotency_key)
            .await;

        match exec_res {
            Ok(result_json) => {
                let text = serde_json::to_string_pretty(&result_json).map_err(|e| {
                    McpError::internal_error(format!("json serialization error: {e}"), None)
                })?;
                if let Some((scope, key)) = active_idemp {
                    IdempotencyRepo::store_response(&self.state.pool, &scope, &key, &text)
                        .await
                        .map_err(app_err_to_mcp)?;
                }
                Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
            }
            Err(err) => {
                if let Some((scope, key)) = active_idemp {
                    let _ = IdempotencyRepo::release(&self.state.pool, &scope, &key).await;
                }
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_whatsapp_send(
        &self,
        input: WhatsAppSendInput,
        device_id: String,
        own_jid: String,
        own_push_name: String,
        client: std::sync::Arc<dyn rust_wa_core::traits::DeviceClient>,
        recipient: String,
        idempotency_key: Option<String>,
    ) -> Result<serde_json::Value, McpError> {
        let send_type = input.send_type.trim().to_ascii_lowercase();

        let map_cards = |cards: &[crate::mcp::schemas::McpInteractiveCard]| -> Vec<InteractiveCard> {
            cards
                .iter()
                .map(|c| InteractiveCard {
                    title: c.title.clone(),
                    body: c.body.clone(),
                    footer: c.footer.clone(),
                    image_url: c.image_url.clone(),
                    buttons: c
                        .buttons
                        .iter()
                        .map(|b| InteractiveButton {
                            id: b.id.clone(),
                            title: b.title.clone(),
                        })
                        .collect(),
                })
                .collect()
        };

        // Scheduled execution path if scheduled_at is supplied
        if let Some(raw_sched) = input
            .scheduled_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let tz_str = input
                .timezone
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("UTC");
            let tz = parse_timezone(tz_str).map_err(app_err_to_mcp)?;
            let next_run_dt = parse_scheduled_at_utc(raw_sched, tz_str).map_err(app_err_to_mcp)?;
            let next_run = next_run_dt.to_rfc3339_opts(SecondsFormat::Secs, true);
            let rec_str = input.recurrence.as_deref().unwrap_or("once");
            let recurrence = ScheduleRecurrence::parse(rec_str).ok_or_else(|| {
                McpError::invalid_params(format!("invalid recurrence '{rec_str}'"), None)
            })?;
            let day_of_month = if recurrence == ScheduleRecurrence::Monthly {
                input
                    .day_of_month
                    .map(i64::from)
                    .or_else(|| Some(i64::from(next_run_dt.with_timezone(&tz).date_naive().day())))
            } else {
                input.day_of_month.map(i64::from)
            };
            let end_at = input
                .end_at
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| parse_scheduled_at_utc(s, tz_str))
                .transpose()
                .map_err(app_err_to_mcp)?
                .map(|dt| dt.to_rfc3339_opts(SecondsFormat::Secs, true));
            let weekdays_json = serde_json::to_string(&input.weekdays).unwrap_or_else(|_| "[]".to_string());

            let (msg_type, payload_json) = match send_type.as_str() {
                "text" => {
                    let msg = require_str(&input.message, "message")?;
                    let payload = ScheduledTextPayload {
                        message: msg.to_string(),
                        reply_message_id: input.reply_message_id.clone(),
                        mentions: input.mentions.clone(),
                        is_forwarded: input.is_forwarded,
                        duration: input.duration,
                    };
                    ("text".to_string(), serde_json::to_string(&payload).unwrap())
                }
                "image" | "video" | "audio" | "document" | "file" | "sticker" => {
                    let kind = match send_type.as_str() {
                        "image" => MediaKind::Image,
                        "video" => MediaKind::Video,
                        "audio" => MediaKind::Audio,
                        "sticker" => MediaKind::Sticker,
                        _ => MediaKind::File,
                    };
                    let data_base64 = if let Some(b64) = input
                        .content_base64
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                        let decoded = base64::engine::general_purpose::STANDARD
                            .decode(stripped)
                            .map_err(|e| {
                                McpError::invalid_params(format!("invalid content_base64: {e}"), None)
                            })?;
                        if decoded.is_empty() {
                            return Err(McpError::invalid_params(
                                "media payload must not be empty",
                                None,
                            ));
                        }
                        if decoded.len() > self.state.config.max_file_size {
                            return Err(McpError::invalid_params(
                                "media exceeds max_file_size",
                                None,
                            ));
                        }
                        Some(stripped.to_string())
                    } else {
                        None
                    };

                    let media_url = if data_base64.is_none() {
                        let url = input
                            .media_url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .ok_or_else(|| {
                                McpError::invalid_params(
                                    "media_url or content_base64 is required for scheduled media sends",
                                    None,
                                )
                            })?;
                        let _ = validate_outbound_url(url, self.state.config.allow_private_urls)
                            .await
                            .map_err(app_err_to_mcp)?;
                        Some(url.to_string())
                    } else {
                        None
                    };

                    let mime_type = input
                        .mime_type
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| default_mime_for_kind(kind).to_string());
                    let payload = ScheduledMediaPayload {
                        caption: input.caption.clone().or(input.message.clone()),
                        filename: input.filename.clone(),
                        mime_type,
                        data_base64,
                        media_url,
                        view_once: input.view_once,
                        compress: input.compress,
                        ptt: input.ptt,
                        media_duration: input.media_duration,
                    };
                    (send_type.clone(), serde_json::to_string(&payload).unwrap())
                }
                "contact" => {
                    let cmd = SendContactCmd {
                        phone: recipient.clone(),
                        contact_name: require_str(&input.name, "name")?.to_string(),
                        contact_phone: require_str(&input.contact_phone, "contact_phone")?
                            .to_string(),
                        message_id: None,
                    };
                    ("contact".to_string(), serde_json::to_string(&cmd).unwrap())
                }
                "link" => {
                    let cmd = SendLinkCmd {
                        phone: recipient.clone(),
                        link: require_str(&input.link, "link")?.to_string(),
                        caption: input.caption.clone(),
                        message_id: None,
                    };
                    ("link".to_string(), serde_json::to_string(&cmd).unwrap())
                }
                "location" => {
                    let lat = input.latitude.ok_or_else(|| {
                        McpError::invalid_params("'latitude' is required for location", None)
                    })?;
                    let lng = input.longitude.ok_or_else(|| {
                        McpError::invalid_params("'longitude' is required for location", None)
                    })?;
                    let cmd = SendLocationCmd {
                        phone: recipient.clone(),
                        latitude: lat,
                        longitude: lng,
                        name: input.name.clone(),
                        address: input.address.clone(),
                        message_id: None,
                    };
                    ("location".to_string(), serde_json::to_string(&cmd).unwrap())
                }
                "poll" => {
                    let question = require_str(&input.question, "question")?.to_string();
                    let valid_opts: Vec<&str> = input
                        .options
                        .iter()
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                        .collect();
                    if valid_opts.len() < 2 {
                        return Err(McpError::invalid_params(
                            "poll requires at least 2 non-empty options",
                            None,
                        ));
                    }
                    let cmd = SendPollCmd {
                        phone: recipient.clone(),
                        question,
                        options: input.options.clone(),
                        max_answer: input.max_answer,
                        message_id: None,
                    };
                    ("poll".to_string(), serde_json::to_string(&cmd).unwrap())
                }
                "interactive" => {
                    let cmd = SendInteractiveCmd {
                        phone: recipient.clone(),
                        body: require_str(&input.message, "message")?.to_string(),
                        footer: input.footer.clone(),
                        buttons: input
                            .buttons
                            .iter()
                            .map(|b| InteractiveButton {
                                id: b.id.clone(),
                                title: b.title.clone(),
                            })
                            .collect(),
                        cards: map_cards(&input.cards),
                        message_id: None,
                    };
                    (
                        "interactive".to_string(),
                        serde_json::to_string(&cmd).unwrap(),
                    )
                }
                other => {
                    return Err(McpError::invalid_params(
                        format!("unsupported whatsapp_send type '{other}'"),
                        None,
                    ));
                }
            };

            let sched = ScheduleRepo::create(
                &self.state.pool,
                CreateScheduleInput {
                    id: Uuid::new_v4().to_string(),
                    device_id: device_id.clone(),
                    account: device_account_key(&device_id, &own_jid),
                    recipient,
                    message_type: msg_type,
                    payload_json,
                    scheduled_at: raw_sched.to_string(),
                    timezone: tz_str.to_string(),
                    recurrence,
                    weekdays_json,
                    day_of_month,
                    end_at,
                    occurrence_limit: input.occurrence_limit.map(i64::from),
                    next_run_at: next_run,
                    idempotency_key,
                },
            )
            .await
            .map_err(app_err_to_mcp)?;
            return Ok(serde_json::json!({
                "status": "scheduled",
                "schedule_id": sched.id,
                "next_run_at": sched.next_run_at
            }));
        }

        match send_type.as_str() {
            "text" => {
                let message = require_str(&input.message, "message")?.to_string();
                let outcome = client
                    .send_text(SendTextCmd {
                        phone: recipient,
                        message: message.clone(),
                        reply_message_id: input.reply_message_id.clone(),
                        mentions: input.mentions.clone(),
                        is_forwarded: input.is_forwarded,
                        duration_secs: input.duration,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let ctx = if input.reply_message_id.is_some() || !input.mentions.is_empty() {
                    serde_json::json!({
                        "reply_message_id": input.reply_message_id,
                        "mentions": input.mentions,
                    })
                    .to_string()
                } else {
                    String::new()
                };
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: message,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type: String::new(),
                            filename: String::new(),
                            mime_type: String::new(),
                            url: String::new(),
                            direct_path: String::new(),
                            media_key: None,
                            file_sha256: None,
                            file_enc_sha256: None,
                            file_length: 0,
                            context_metadata: ctx,
                        },
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            "image" | "video" | "audio" | "document" | "file" | "sticker" => {
                let kind = match send_type.as_str() {
                    "image" => MediaKind::Image,
                    "video" => MediaKind::Video,
                    "audio" => MediaKind::Audio,
                    "sticker" => MediaKind::Sticker,
                    _ => MediaKind::File,
                };
                let (data, fetched_mime, fetched_name) = if let Some(b64) = input
                    .content_base64
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(stripped)
                        .map_err(|e| {
                            McpError::invalid_params(format!("invalid content_base64: {e}"), None)
                        })?;
                    if decoded.len() > self.state.config.max_file_size {
                        return Err(McpError::invalid_params("media exceeds max_file_size", None));
                    }
                    (Bytes::from(decoded), None, None)
                } else if let Some(url) = input
                    .media_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let fetched = fetch_remote_media(
                        url,
                        self.state.config.max_file_size,
                        self.state.config.allow_private_urls,
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                    (fetched.bytes, fetched.mime_type, fetched.filename)
                } else {
                    return Err(McpError::invalid_params(
                        "media_url or content_base64 is required for media sends",
                        None,
                    ));
                };

                if data.is_empty() {
                    return Err(McpError::invalid_params(
                        "media payload must not be empty",
                        None,
                    ));
                }

                let mime_type = input
                    .mime_type
                    .filter(|s| !s.trim().is_empty())
                    .or(fetched_mime)
                    .unwrap_or_else(|| default_mime_for_kind(kind).to_string());
                let filename = input.filename.or(fetched_name);
                let caption = input.caption.or(input.message);
                let file_len = data.len() as i64;
                let caption_str = caption.clone().unwrap_or_default();
                let filename_str = filename.clone().unwrap_or_default();

                let outcome = client
                    .send_media(SendMediaCmd {
                        phone: recipient,
                        kind,
                        data,
                        filename,
                        mime_type: mime_type.clone(),
                        caption,
                        reply_message_id: input.reply_message_id.clone(),
                        view_once: input.view_once,
                        compress: input.compress,
                        ptt: input.ptt,
                        is_forwarded: input.is_forwarded,
                        duration_secs: input.duration,
                        media_duration_secs: input.media_duration,
                        reused_upload: None,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;

                let ctx = if input.reply_message_id.is_some() {
                    serde_json::json!({
                        "reply_message_id": input.reply_message_id,
                        "mentions": Vec::<String>::new(),
                    })
                    .to_string()
                } else {
                    String::new()
                };
                let media_type = if kind == MediaKind::Audio && input.ptt {
                    "ptt".to_string()
                } else {
                    kind.as_str().to_string()
                };
                let mf = media_fields_from_outcome(&outcome, file_len);

                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: caption_str,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type,
                            filename: filename_str,
                            mime_type,
                            url: mf.url,
                            direct_path: mf.direct_path,
                            media_key: mf.media_key,
                            file_sha256: mf.file_sha256,
                            file_enc_sha256: mf.file_enc_sha256,
                            file_length: mf.file_length,
                            context_metadata: ctx,
                        },
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            "location" => {
                let latitude = input.latitude.ok_or_else(|| {
                    McpError::invalid_params("'latitude' is required for location", None)
                })?;
                let longitude = input.longitude.ok_or_else(|| {
                    McpError::invalid_params("'longitude' is required for location", None)
                })?;
                let preview = format!("{latitude:.6},{longitude:.6}");
                let outcome = client
                    .send_location(SendLocationCmd {
                        phone: recipient,
                        latitude,
                        longitude,
                        name: input.name,
                        address: input.address,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: preview,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type: "location".to_string(),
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
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            "contact" => {
                let contact_name = require_str(&input.name, "name")?.to_string();
                let contact_phone = require_str(&input.contact_phone, "contact_phone")?.to_string();
                let preview = format!("{contact_name}: {contact_phone}");
                let outcome = client
                    .send_contact(SendContactCmd {
                        phone: recipient,
                        contact_name,
                        contact_phone,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: preview,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type: "contact".to_string(),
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
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            "link" => {
                let link = require_str(&input.link, "link")?.to_string();
                let preview = match &input.caption {
                    Some(c) if !c.is_empty() => format!("{c}\n{link}"),
                    _ => link.clone(),
                };
                let outcome = client
                    .send_link(SendLinkCmd {
                        phone: recipient,
                        link,
                        caption: input.caption,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: preview,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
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
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            "poll" => {
                let question = require_str(&input.question, "question")?.to_string();
                let outcome = client
                    .send_poll(SendPollCmd {
                        phone: recipient,
                        question: question.clone(),
                        options: input.options,
                        max_answer: input.max_answer,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: question,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
                            media_type: "poll".to_string(),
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
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            "interactive" => {
                let body = require_str(&input.message, "message")?.to_string();
                let cards = map_cards(&input.cards);
                let outcome = client
                    .send_interactive(SendInteractiveCmd {
                        phone: recipient,
                        body: body.clone(),
                        footer: input.footer,
                        buttons: input
                            .buttons
                            .into_iter()
                            .map(|b| InteractiveButton {
                                id: b.id,
                                title: b.title,
                            })
                            .collect(),
                        cards,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: outcome.message_id.clone(),
                            chat_jid: outcome.chat_jid.clone(),
                            device_id,
                            sender: own_jid,
                            sender_name: own_push_name,
                            content: body,
                            timestamp: outcome.timestamp.clone(),
                            is_from_me: true,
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
                        None,
                    )
                    .await;
                self.state.metrics.inc_message_sent();
                Ok(serde_json::to_value(outcome).unwrap())
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_send type '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_schedule",
        description = "Manage scheduled sends (list, get, pause, resume, cancel)"
    )]
    pub async fn whatsapp_schedule(
        &self,
        Parameters(input): Parameters<WhatsAppScheduleInput>,
    ) -> Result<CallToolResult, McpError> {
        let (record, _) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;

        match input.action.trim().to_ascii_lowercase().as_str() {
            "list" => {
                let page = ScheduleRepo::list(
                    &self.state.pool,
                    &record.device_id,
                    &ScheduleListFilter {
                        status: input.status,
                        limit: input.limit,
                        offset: input.offset,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(page)
            }
            "get" => {
                let id = require_str(&input.schedule_id, "schedule_id")?;
                let sched = ScheduleRepo::get(&self.state.pool, &record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(sched)
            }
            "pause" => {
                let id = require_str(&input.schedule_id, "schedule_id")?;
                let sched = self
                    .state
                    .schedule_worker
                    .pause(&record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(sched)
            }
            "resume" => {
                let id = require_str(&input.schedule_id, "schedule_id")?;
                let sched = self
                    .state
                    .schedule_worker
                    .resume(&record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(sched)
            }
            "cancel" => {
                let id = require_str(&input.schedule_id, "schedule_id")?;
                let sched = self
                    .state
                    .schedule_worker
                    .cancel(&record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(sched)
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_schedule action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_blast",
        description = "Preview, create, inspect, and control CSV Blast campaigns (preview, create, list, get, recipients, pause, resume, cancel)"
    )]
    pub async fn whatsapp_blast(
        &self,
        Parameters(input): Parameters<WhatsAppBlastInput>,
    ) -> Result<CallToolResult, McpError> {
        let (record, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;

        match input.action.trim().to_ascii_lowercase().as_str() {
            "preview" => {
                let csv_text = require_str(&input.recipients_csv, "recipients_csv")?;
                if csv_text.len() > self.state.config.max_file_size {
                    return Err(McpError::invalid_params(
                        "recipients_csv exceeds max_file_size",
                        None,
                    ));
                }
                let template = input.template.as_deref().unwrap_or("");
                let msg_type_raw = input
                    .message_type
                    .as_deref()
                    .unwrap_or("text")
                    .trim();
                let _msg_type = BlastMessageType::parse(msg_type_raw).ok_or_else(|| {
                    McpError::invalid_params(
                        format!("unsupported blast message_type '{msg_type_raw}'"),
                        None,
                    )
                })?;
                let parsed = parse_and_render_blast_csv(csv_text.as_bytes(), template)
                    .map_err(app_err_to_mcp)?;
                let snap = client.status().await;
                let live_jid = if snap.jid.is_empty() {
                    record.jid.as_str()
                } else {
                    snap.jid.as_str()
                };
                let sender_ref = compute_device_sender_ref(&record, Some(live_jid));
                json_tool_result(BlastPreviewResult {
                    total_recipients: parsed.total_recipients,
                    skipped_duplicates: parsed.skipped_duplicates,
                    preview: parsed.preview_rows,
                    sender_ref,
                })
            }
            "create" => {
                let csv_text = require_str(&input.recipients_csv, "recipients_csv")?;
                if csv_text.len() > self.state.config.max_file_size {
                    return Err(McpError::invalid_params(
                        "recipients_csv exceeds max_file_size",
                        None,
                    ));
                }
                let name = input
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Untitled Blast")
                    .to_string();
                let msg_type_raw = input
                    .message_type
                    .as_deref()
                    .unwrap_or("text")
                    .trim();
                let message_type = BlastMessageType::parse(msg_type_raw).ok_or_else(|| {
                    McpError::invalid_params(
                        format!("unsupported blast message_type '{msg_type_raw}'"),
                        None,
                    )
                })?;
                let template = input.template.as_deref().unwrap_or("");
                let interval_seconds = input.interval_seconds.unwrap_or(5);
                if !(2..=60).contains(&interval_seconds) {
                    return Err(McpError::invalid_params(
                        "interval_seconds must be between 2 and 60",
                        None,
                    ));
                }

                let snap = client.status().await;
                let live_jid = if snap.jid.is_empty() {
                    record.jid.as_str()
                } else {
                    snap.jid.as_str()
                };
                let expected_sender_ref = compute_device_sender_ref(&record, Some(live_jid));
                let provided_sender_ref = require_str(&input.sender_ref, "sender_ref")?;
                verify_sender_ref(&expected_sender_ref, provided_sender_ref)
                    .map_err(app_err_to_mcp)?;

                let asset_json = match message_type {
                    BlastMessageType::Text => String::new(),
                    BlastMessageType::Image | BlastMessageType::Video | BlastMessageType::File => {
                        if let Some(url) = input
                            .media_url
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let _ = validate_outbound_url(url, self.state.config.allow_private_urls)
                                .await
                                .map_err(app_err_to_mcp)?;
                            serde_json::to_string(&BlastAsset {
                                data_base64: None,
                                media_url: Some(url.to_string()),
                                mime_type: input.mime_type.clone().unwrap_or_default(),
                                filename: input.filename.clone(),
                            })
                            .unwrap()
                        } else if let Some(b64) = input
                            .content_base64
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                            let decoded = base64::engine::general_purpose::STANDARD
                                .decode(stripped)
                                .map_err(|e| {
                                    McpError::invalid_params(
                                        format!("invalid base64 media: {e}"),
                                        None,
                                    )
                                })?;
                            if decoded.is_empty() {
                                return Err(McpError::invalid_params(
                                    "media payload must not be empty",
                                    None,
                                ));
                            }
                            if decoded.len() > self.state.config.max_file_size {
                                return Err(McpError::invalid_params(
                                    "media exceeds max_file_size",
                                    None,
                                ));
                            }
                            serde_json::to_string(&BlastAsset {
                                data_base64: Some(stripped.to_string()),
                                media_url: None,
                                mime_type: input.mime_type.clone().unwrap_or_default(),
                                filename: input.filename.clone(),
                            })
                            .unwrap()
                        } else {
                            return Err(McpError::invalid_params(
                                format!(
                                    "media_url or content_base64 is required for message_type '{}'",
                                    message_type.as_str()
                                ),
                                None,
                            ));
                        }
                    }
                };

                let explicit_scheduled_at = match input
                    .scheduled_at
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    Some(raw) => {
                        let tz = input.timezone.as_deref().unwrap_or("UTC");
                        Some(
                            parse_scheduled_at_utc(raw, tz)
                                .map_err(app_err_to_mcp)?
                                .to_rfc3339_opts(SecondsFormat::Secs, true),
                        )
                    }
                    None => None,
                };

                let mut hash_buf = Vec::new();
                hash_buf.extend_from_slice(name.as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(message_type.as_str().as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(template.as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(interval_seconds.to_string().as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(explicit_scheduled_at.as_deref().unwrap_or("").as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(asset_json.as_bytes());
                hash_buf.push(0);
                hash_buf.extend_from_slice(csv_text.as_bytes());
                let request_hash = sha256_hex(&hash_buf);

                let scheduled_at = explicit_scheduled_at.unwrap_or_else(now_rfc3339);
                let parsed = parse_and_render_blast_csv(csv_text.as_bytes(), template)
                    .map_err(app_err_to_mcp)?;
                let account = device_account_key(&record.device_id, live_jid);
                let created = BlastRepo::create(
                    &self.state.pool,
                    CreateBlastInput {
                        id: Uuid::new_v4().to_string(),
                        device_id: record.device_id.clone(),
                        account,
                        name,
                        message_type,
                        asset_json,
                        request_hash,
                        interval_seconds,
                        scheduled_at,
                        idempotency_key: None,
                        recipients: parsed.recipients,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(created)
            }
            "list" => {
                let page = BlastRepo::list(
                    &self.state.pool,
                    &record.device_id,
                    &BlastListFilter {
                        status: input.status,
                        limit: input.limit,
                        offset: input.offset,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(page)
            }
            "get" => {
                let id = require_str(&input.blast_id, "blast_id")?;
                let blast = BlastRepo::get(&self.state.pool, &record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(blast)
            }
            "recipients" => {
                let id = require_str(&input.blast_id, "blast_id")?;
                let page = BlastRepo::list_recipients(
                    &self.state.pool,
                    &record.device_id,
                    id,
                    &BlastListFilter {
                        status: input.status,
                        limit: input.limit,
                        offset: input.offset,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(page)
            }
            "pause" => {
                let id = require_str(&input.blast_id, "blast_id")?;
                let blast = self
                    .state
                    .blast_worker
                    .pause(&record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(blast)
            }
            "resume" => {
                let id = require_str(&input.blast_id, "blast_id")?;
                let blast = self
                    .state
                    .blast_worker
                    .resume(&record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(blast)
            }
            "cancel" => {
                let id = require_str(&input.blast_id, "blast_id")?;
                let blast = self
                    .state
                    .blast_worker
                    .cancel(&record.device_id, id)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(blast)
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_blast action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_message",
        description = "Perform actions on messages (react, revoke, delete, edit, read, played, star, unstar, pin, unpin, forward, download)"
    )]
    pub async fn whatsapp_message(
        &self,
        Parameters(input): Parameters<WhatsAppMessageInput>,
    ) -> Result<CallToolResult, McpError> {
        let (record, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;
        let snap = client.status().await;

        let action = input.action.trim().to_ascii_lowercase();
        if action == "download" {
            let chat_opt = input
                .phone
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(normalize_jid)
                .transpose()
                .map_err(app_err_to_mcp)?;
            let stored = MessageRepo::get(
                &self.state.pool,
                &record.device_id,
                &input.message_id,
                chat_opt.as_deref(),
            )
            .await
            .map_err(app_err_to_mcp)?;
            let dl = client
                .download_media(MediaDownloadRef {
                    message_id: stored.id.clone(),
                    chat_jid: stored.chat_jid.clone(),
                    media_type: stored.media_type.clone(),
                    url: stored.url,
                    direct_path: stored.direct_path,
                    media_key: stored.media_key,
                    file_sha256: stored.file_sha256,
                    file_enc_sha256: stored.file_enc_sha256,
                    file_length: stored.file_length.max(0) as u64,
                    mime_type: stored.mime_type,
                    filename: stored.filename,
                })
                .await
                .map_err(app_err_to_mcp)?;
            self.state.metrics.inc_media_download();
            let b64 = base64::engine::general_purpose::STANDARD.encode(&dl.data);
            return json_tool_result(serde_json::json!({
                "message_id": stored.id,
                "chat_jid": stored.chat_jid,
                "media_type": dl.media_type,
                "mime_type": dl.mime_type,
                "filename": dl.filename,
                "file_length": dl.data.len(),
                "data_base64": b64,
            }));
        }

        if action == "forward" {
            let target_raw = require_str(&input.target_phone, "target_phone")?;
            let target_jid = normalize_jid(target_raw).map_err(app_err_to_mcp)?;
            let source_chat = input
                .phone
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(normalize_jid)
                .transpose()
                .map_err(app_err_to_mcp)?;
            let stored = MessageRepo::get(
                &self.state.pool,
                &record.device_id,
                &input.message_id,
                source_chat.as_deref(),
            )
            .await
            .map_err(app_err_to_mcp)?;
            let media_kind = match stored.media_type.as_str() {
                "image" => Some(MediaKind::Image),
                "video" => Some(MediaKind::Video),
                "audio" | "ptt" => Some(MediaKind::Audio),
                "document" | "file" => Some(MediaKind::File),
                "sticker" => Some(MediaKind::Sticker),
                _ => None,
            };
            let outcome = if let Some(kind) = media_kind {
                let is_ptt = stored.media_type == "ptt";
                let can_reuse_upload = !input.force_reupload
                    && stored.file_sha256.as_ref().is_some_and(|v| !v.is_empty())
                    && stored.media_key.as_ref().is_some_and(|v| !v.is_empty())
                    && (!stored.direct_path.is_empty() || !stored.url.is_empty());
                let caption = if stored.content.is_empty() {
                    None
                } else {
                    Some(stored.content.clone())
                };

                let (data, fname, mime_type, file_len, reused_upload) = if can_reuse_upload {
                    let fname = (!stored.filename.is_empty()).then(|| stored.filename.clone());
                    let mime = if stored.mime_type.trim().is_empty() {
                        default_mime_for_kind(kind).to_string()
                    } else {
                        stored.mime_type.clone()
                    };
                    let reused = UploadedMediaMetadata {
                        url: stored.url.clone(),
                        direct_path: stored.direct_path.clone(),
                        media_key: stored.media_key.clone().unwrap_or_default(),
                        file_sha256: stored.file_sha256.clone().unwrap_or_default(),
                        file_enc_sha256: stored.file_enc_sha256.clone().unwrap_or_default(),
                        file_length: stored.file_length,
                    };
                    (Bytes::new(), fname, mime, stored.file_length, Some(reused))
                } else {
                    let dl = client
                        .download_media(MediaDownloadRef {
                            message_id: stored.id.clone(),
                            chat_jid: stored.chat_jid.clone(),
                            media_type: stored.media_type.clone(),
                            url: stored.url.clone(),
                            direct_path: stored.direct_path.clone(),
                            media_key: stored.media_key.clone(),
                            file_sha256: stored.file_sha256.clone(),
                            file_enc_sha256: stored.file_enc_sha256.clone(),
                            file_length: stored.file_length.max(0) as u64,
                            mime_type: stored.mime_type.clone(),
                            filename: stored.filename.clone(),
                        })
                        .await
                        .map_err(app_err_to_mcp)?;
                    let file_len = dl.data.len() as i64;
                    let fname = if dl.filename.is_empty() {
                        None
                    } else {
                        Some(dl.filename.clone())
                    };
                    let mime = if dl.mime_type.trim().is_empty() {
                        default_mime_for_kind(kind).to_string()
                    } else {
                        dl.mime_type
                    };
                    (dl.data, fname, mime, file_len, None)
                };

                let out = client
                    .send_media(SendMediaCmd {
                        phone: target_jid,
                        kind,
                        data,
                        filename: fname.clone(),
                        mime_type: mime_type.clone(),
                        caption,
                        reply_message_id: None,
                        view_once: false,
                        compress: true,
                        ptt: is_ptt,
                        is_forwarded: true,
                        duration_secs: None,
                        media_duration_secs: None,
                        reused_upload,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let mf = media_fields_from_outcome(&out, file_len);
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: out.message_id.clone(),
                            chat_jid: out.chat_jid.clone(),
                            device_id: record.device_id,
                            sender: snap.jid,
                            sender_name: snap.push_name,
                            content: stored.content,
                            timestamp: out.timestamp.clone(),
                            is_from_me: true,
                            media_type: stored.media_type,
                            filename: fname.unwrap_or_default(),
                            mime_type,
                            url: mf.url,
                            direct_path: mf.direct_path,
                            media_key: mf.media_key,
                            file_sha256: mf.file_sha256,
                            file_enc_sha256: mf.file_enc_sha256,
                            file_length: mf.file_length,
                            context_metadata: String::new(),
                        },
                        None,
                    )
                    .await;
                out
            } else {
                let text = if stored.content.is_empty() {
                    format!("[{}]", stored.media_type)
                } else {
                    stored.content
                };
                let out = client
                    .send_text(SendTextCmd {
                        phone: target_jid,
                        message: text.clone(),
                        reply_message_id: None,
                        mentions: Vec::new(),
                        is_forwarded: true,
                        duration_secs: None,
                        message_id: None,
                    })
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = self
                    .state
                    .device_manager
                    .record_outgoing_message(
                        UpsertMessageParams {
                            id: out.message_id.clone(),
                            chat_jid: out.chat_jid.clone(),
                            device_id: record.device_id,
                            sender: snap.jid,
                            sender_name: snap.push_name,
                            content: text,
                            timestamp: out.timestamp.clone(),
                            is_from_me: true,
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
                        None,
                    )
                    .await;
                out
            };
            self.state.metrics.inc_message_sent();
            return json_tool_result(outcome);
        }

        let phone_raw = require_str(&input.phone, "phone")?;
        let chat_jid = normalize_jid(phone_raw).map_err(app_err_to_mcp)?;

        match action.as_str() {
            "react" => {
                let emoji = input.emoji.unwrap_or_default();
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    false,
                )
                .await;
                let outcome = client
                    .react_message(&chat_jid, &input.message_id, &emoji, ctx)
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = MessageRepo::upsert_reaction(
                    &self.state.pool,
                    UpsertReactionParams {
                        device_id: record.device_id,
                        chat_jid,
                        message_id: input.message_id,
                        reactor_jid: snap.jid,
                        emoji,
                        is_from_me: true,
                        reaction_timestamp: outcome.timestamp.clone(),
                    },
                )
                .await;
                json_tool_result(outcome)
            }
            "revoke" => {
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    true,
                )
                .await;
                let outcome = client
                    .revoke_message(&chat_jid, &input.message_id, ctx)
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = MessageRepo::mark_revoked(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                )
                .await;
                json_tool_result(outcome)
            }
            "delete" => {
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    true,
                )
                .await;
                client
                    .delete_message(&chat_jid, &input.message_id, ctx)
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = MessageRepo::delete_message(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                )
                .await;
                json_tool_result(serde_json::json!({ "deleted": true }))
            }
            "edit" | "update" => {
                let new_text = require_str(&input.message, "message")?;
                let outcome = client
                    .update_message(&chat_jid, &input.message_id, new_text)
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = MessageRepo::record_edit(
                    &self.state.pool,
                    RecordEditParams {
                        device_id: record.device_id,
                        chat_jid,
                        original_message_id: input.message_id,
                        edit_event_id: outcome.message_id.clone(),
                        editor: snap.jid,
                        new_content: new_text.to_string(),
                        edited_at: outcome.timestamp.clone(),
                    },
                )
                .await;
                json_tool_result(outcome)
            }
            "read" => {
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    false,
                )
                .await;
                client
                    .mark_read(&chat_jid, vec![input.message_id], ctx.participant.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "read": true }))
            }
            "played" => {
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    false,
                )
                .await;
                client
                    .mark_played(&chat_jid, &input.message_id, ctx.participant.as_deref())
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "played": true }))
            }
            "star" | "unstar" => {
                let starred = action == "star";
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    true,
                )
                .await;
                client
                    .star_message(&chat_jid, &input.message_id, starred, ctx)
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = MessageRepo::set_starred(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    starred,
                )
                .await;
                json_tool_result(serde_json::json!({ "starred": starred }))
            }
            "pin" | "unpin" => {
                let pinned = action == "pin";
                let ctx = resolve_target_context(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    input.from_me,
                    input.participant,
                    true,
                )
                .await;
                client
                    .pin_message(&chat_jid, &input.message_id, pinned, input.duration, ctx)
                    .await
                    .map_err(app_err_to_mcp)?;
                let _ = MessageRepo::set_pinned(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &input.message_id,
                    pinned,
                )
                .await;
                json_tool_result(serde_json::json!({ "pinned": pinned }))
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_message action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_chat",
        description = "List chats/contacts, read message history, and manage chat settings (list_chats, list_contacts, get_messages, archive, unarchive, pin, unpin, read, unread, set_disappearing, request_history)"
    )]
    pub async fn whatsapp_chat(
        &self,
        Parameters(input): Parameters<WhatsAppChatInput>,
    ) -> Result<CallToolResult, McpError> {
        let (record, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;

        let action = input.action.trim().to_ascii_lowercase();
        match action.as_str() {
            "list_chats" => {
                let page = ChatRepo::list(
                    &self.state.pool,
                    &record.device_id,
                    &ChatListFilter {
                        limit: input.limit,
                        offset: input.offset,
                        search: input.search,
                        has_media: input.has_media,
                        archived: input.archived,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(page)
            }
            "list_contacts" => {
                let contacts = client.list_contacts().await.map_err(app_err_to_mcp)?;
                json_tool_result(contacts)
            }
            "get_messages" => {
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                let page = MessageRepo::list_for_chat(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &ChatMessagesFilter {
                        limit: input.limit,
                        offset: input.offset,
                        start_time: input.start_time,
                        end_time: input.end_time,
                        media_only: input.media_only,
                        is_from_me: input.is_from_me,
                        search: input.search,
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(page)
            }
            "archive" | "unarchive" => {
                let archived = action == "archive";
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                client
                    .set_chat_archive(&chat_jid, archived)
                    .await
                    .map_err(app_err_to_mcp)?;
                ChatRepo::set_archived(&self.state.pool, &record.device_id, &chat_jid, archived)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "archived": archived }))
            }
            "pin" | "unpin" => {
                let pinned = action == "pin";
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                client
                    .set_chat_pin(&chat_jid, pinned)
                    .await
                    .map_err(app_err_to_mcp)?;
                ChatRepo::set_pinned(&self.state.pool, &record.device_id, &chat_jid, pinned)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "pinned": pinned }))
            }
            "read" => {
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                client
                    .set_chat_read(&chat_jid, true)
                    .await
                    .map_err(app_err_to_mcp)?;
                let msgs = MessageRepo::list_for_chat(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    &ChatMessagesFilter {
                        limit: Some(20),
                        is_from_me: Some(false),
                        ..Default::default()
                    },
                )
                .await
                .map_err(app_err_to_mcp)?;
                if is_group_jid(&chat_jid) {
                    let mut by_sender: BTreeMap<String, Vec<String>> = BTreeMap::new();
                    for m in msgs.data {
                        by_sender.entry(m.sender).or_default().push(m.id);
                    }
                    for (sender, ids) in by_sender {
                        if !ids.is_empty() {
                            let participant =
                                (!sender.trim().is_empty()).then_some(sender.as_str());
                            client
                                .mark_read(&chat_jid, ids, participant)
                                .await
                                .map_err(app_err_to_mcp)?;
                        }
                    }
                } else {
                    let ids: Vec<String> = msgs.data.into_iter().map(|m| m.id).collect();
                    if !ids.is_empty() {
                        client
                            .mark_read(&chat_jid, ids, None)
                            .await
                            .map_err(app_err_to_mcp)?;
                    }
                }
                ChatRepo::set_unread_count(&self.state.pool, &record.device_id, &chat_jid, 0)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "read": true }))
            }
            "unread" => {
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                client
                    .set_chat_read(&chat_jid, false)
                    .await
                    .map_err(app_err_to_mcp)?;
                ChatRepo::set_unread_count(&self.state.pool, &record.device_id, &chat_jid, 1)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "read": false }))
            }
            "set_disappearing" => {
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                let timer = match input.timer_seconds {
                    Some(t) if matches!(t, 0 | 86400 | 604800 | 7776000) => t,
                    _ => {
                        return Err(McpError::invalid_params(
                            "timer_seconds must be one of 0, 86400, 604800, 7776000",
                            None,
                        ));
                    }
                };
                client
                    .set_chat_disappearing(&chat_jid, timer)
                    .await
                    .map_err(app_err_to_mcp)?;
                ChatRepo::set_ephemeral_expiration(
                    &self.state.pool,
                    &record.device_id,
                    &chat_jid,
                    timer,
                )
                .await
                .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "timer_seconds": timer }))
            }
            "request_history" => {
                let raw_chat = require_str(&input.chat_jid, "chat_jid")?;
                let chat_jid = normalize_jid(raw_chat).map_err(app_err_to_mcp)?;
                client
                    .request_chat_history(
                        &chat_jid,
                        input.oldest_message_id.as_deref().unwrap_or(""),
                        input.oldest_from_me.unwrap_or(false),
                        input.count.unwrap_or(50),
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "requested": true }))
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_chat action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_group",
        description = "Manage WhatsApp groups, participants, photos, CSV exports, permissions, invite links, and join requests"
    )]
    pub async fn whatsapp_group(
        &self,
        Parameters(input): Parameters<WhatsAppGroupInput>,
    ) -> Result<CallToolResult, McpError> {
        let (_, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;

        let action = input.action.trim().to_ascii_lowercase();
        let normalize_gid = |raw: &str| -> Result<String, McpError> {
            let t = raw.trim();
            if t.contains('@') {
                normalize_jid(t).map_err(app_err_to_mcp)
            } else {
                Ok(format!("{t}@g.us"))
            }
        };

        match action.as_str() {
            "list" => {
                let groups = client
                    .list_joined_groups(input.with_participants.unwrap_or(false))
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(groups)
            }
            "info" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let info = client.group_info(&gid).await.map_err(app_err_to_mcp)?;
                json_tool_result(info)
            }
            "create" => {
                let title = require_str(&input.title, "title")?;
                let parts: Vec<String> = input
                    .participants
                    .iter()
                    .map(|p| normalize_jid(p))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(app_err_to_mcp)?;
                let created = client
                    .create_group(title.trim(), parts)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(created)
            }
            "leave" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                client.leave_group(&gid).await.map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "left": gid }))
            }
            "add_participants" | "remove_participants" | "promote" | "demote" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let act = match action.as_str() {
                    "add_participants" => ParticipantAction::Add,
                    "remove_participants" => ParticipantAction::Remove,
                    "promote" => ParticipantAction::Promote,
                    "demote" => ParticipantAction::Demote,
                    _ => unreachable!(),
                };
                let parts: Vec<String> = input
                    .participants
                    .iter()
                    .map(|p| normalize_jid(p))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(app_err_to_mcp)?;
                if parts.is_empty() {
                    return Err(McpError::invalid_params(
                        "participants must not be empty",
                        None,
                    ));
                }
                let out = client
                    .update_group_participants(&gid, parts, act)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(out)
            }
            "set_name" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let name = require_str(&input.name, "name")?;
                client
                    .set_group_name(&gid, name.trim())
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "updated": true }))
            }
            "set_topic" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let topic = input.topic.unwrap_or_default();
                client
                    .set_group_topic(&gid, &topic)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "updated": true }))
            }
            "set_locked" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let locked = input.locked.unwrap_or(true);
                client
                    .set_group_locked(&gid, locked)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "locked": locked }))
            }
            "set_announce" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let announce = input.announce.unwrap_or(true);
                client
                    .set_group_announce(&gid, announce)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "announce": announce }))
            }
            "set_photo" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let photo_bytes = if let Some(b64) = input
                    .photo_base64
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(stripped)
                        .map_err(|e| {
                            McpError::invalid_params(format!("invalid photo_base64: {e}"), None)
                        })?;
                    if decoded.len() > self.state.config.max_file_size {
                        return Err(McpError::invalid_params(
                            "photo exceeds max_file_size",
                            None,
                        ));
                    }
                    if decoded.is_empty() {
                        None
                    } else {
                        Some(Bytes::from(decoded))
                    }
                } else if let Some(url) = input
                    .media_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let fetched = fetch_remote_media(
                        url,
                        self.state.config.max_file_size,
                        self.state.config.allow_private_urls,
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                    (!fetched.bytes.is_empty()).then_some(fetched.bytes)
                } else {
                    None
                };
                let picture_id = client
                    .set_group_photo(&gid, photo_bytes)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({
                    "group_id": gid,
                    "picture_id": picture_id
                }))
            }
            "export_participants" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let info = client.group_info(&gid).await.map_err(app_err_to_mcp)?;
                let mut wtr = csv::Writer::from_writer(Vec::new());
                wtr.write_record(["jid", "is_admin", "is_super_admin", "display_name"])
                    .map_err(|e| McpError::internal_error(format!("csv write error: {e}"), None))?;
                for p in info.participants {
                    wtr.write_record([
                        sanitize_csv_cell(&p.jid),
                        p.is_admin.to_string(),
                        p.is_super_admin.to_string(),
                        sanitize_csv_cell(p.display_name.as_deref().unwrap_or("")),
                    ])
                    .map_err(|e| McpError::internal_error(format!("csv write error: {e}"), None))?;
                }
                let bytes = wtr
                    .into_inner()
                    .map_err(|e| McpError::internal_error(format!("csv flush error: {e}"), None))?;
                let csv_text = String::from_utf8(bytes).map_err(|e| {
                    McpError::internal_error(format!("csv utf-8 error: {e}"), None)
                })?;
                json_tool_result(serde_json::json!({
                    "group_id": gid,
                    "csv": csv_text
                }))
            }
            "invite_link" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let link = client
                    .group_invite_link(&gid, input.reset.unwrap_or(false))
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "group_id": gid, "invite_link": link }))
            }
            "join_with_link" => {
                let link = require_str(&input.link, "link")?;
                let gid = client
                    .join_group_with_link(link)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "group_id": gid }))
            }
            "info_from_link" => {
                let link = require_str(&input.link, "link")?;
                let info = client
                    .group_info_from_link(link)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(info)
            }
            "list_requests" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let reqs = client
                    .group_participant_requests(&gid)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(reqs)
            }
            "approve_requests" | "reject_requests" => {
                let gid = normalize_gid(require_str(&input.group_id, "group_id")?)?;
                let approve = action == "approve_requests";
                let parts: Vec<String> = input
                    .participants
                    .iter()
                    .map(|p| normalize_jid(p))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(app_err_to_mcp)?;
                client
                    .resolve_group_requests(&gid, parts, approve)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "approved": approve }))
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_group action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_user",
        description = "Inspect user info, avatar, phone registration, privacy, blocklist, business profile, and presence subscriptions"
    )]
    pub async fn whatsapp_user(
        &self,
        Parameters(input): Parameters<WhatsAppUserInput>,
    ) -> Result<CallToolResult, McpError> {
        let (_, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;

        let action = input.action.trim().to_ascii_lowercase();
        match action.as_str() {
            "info" => {
                let jid = normalize_jid(require_str(&input.phone, "phone")?)
                    .map_err(app_err_to_mcp)?;
                let info = client.user_info(&jid).await.map_err(app_err_to_mcp)?;
                json_tool_result(info)
            }
            "avatar" => {
                let jid = normalize_jid(require_str(&input.phone, "phone")?)
                    .map_err(app_err_to_mcp)?;
                let av = client
                    .user_avatar(
                        &jid,
                        input.is_preview.unwrap_or(false),
                        input.is_community.unwrap_or(false),
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(av)
            }
            "set_avatar" => {
                let bytes = if let Some(b64) = input
                    .content_base64
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let stripped = b64.split_once(";base64,").map(|(_, r)| r).unwrap_or(b64);
                    let decoded = base64::engine::general_purpose::STANDARD
                        .decode(stripped)
                        .map_err(|e| {
                            McpError::invalid_params(format!("invalid content_base64: {e}"), None)
                        })?;
                    if decoded.len() > self.state.config.max_file_size {
                        return Err(McpError::invalid_params(
                            "avatar exceeds max_file_size",
                            None,
                        ));
                    }
                    Bytes::from(decoded)
                } else if let Some(url) = input
                    .media_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let fetched = fetch_remote_media(
                        url,
                        self.state.config.max_file_size,
                        self.state.config.allow_private_urls,
                    )
                    .await
                    .map_err(app_err_to_mcp)?;
                    fetched.bytes
                } else {
                    return Err(McpError::invalid_params(
                        "content_base64 or media_url is required for set_avatar",
                        None,
                    ));
                };
                if bytes.is_empty() {
                    return Err(McpError::invalid_params(
                        "avatar image payload must not be empty",
                        None,
                    ));
                }
                client.set_avatar(bytes).await.map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "updated": true }))
            }
            "check" => {
                let raw = require_str(&input.phone, "phone")?;
                let phones: Vec<String> = raw
                    .split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect();
                if phones.is_empty() {
                    return Err(McpError::invalid_params(
                        "phone must contain at least one phone number",
                        None,
                    ));
                }
                let res = client.check_phones(phones).await.map_err(app_err_to_mcp)?;
                json_tool_result(res)
            }
            "privacy" => {
                let priv_res = client.privacy_settings().await.map_err(app_err_to_mcp)?;
                json_tool_result(priv_res)
            }
            "blocklist" => {
                let list = client.list_blocklist().await.map_err(app_err_to_mcp)?;
                json_tool_result(list)
            }
            "block" | "unblock" => {
                let blocked = action == "block";
                let jid = normalize_jid(require_str(&input.phone, "phone")?)
                    .map_err(app_err_to_mcp)?;
                client
                    .set_block(&jid, blocked)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "jid": jid, "blocked": blocked }))
            }
            "set_pushname" => {
                let name = require_str(&input.push_name, "push_name")?.trim();
                client.set_push_name(name).await.map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "push_name": name }))
            }
            "business_profile" => {
                let jid = normalize_jid(require_str(&input.phone, "phone")?)
                    .map_err(app_err_to_mcp)?;
                let profile = client
                    .business_profile(&jid)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(profile)
            }
            "subscribe_presence" => {
                let jid = normalize_jid(require_str(&input.phone, "phone")?)
                    .map_err(app_err_to_mcp)?;
                client
                    .subscribe_presence(&jid)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "subscribed": jid }))
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_user action '{other}'"),
                None,
            )),
        }
    }

    #[tool(
        name = "whatsapp_newsletter",
        description = "List, inspect, follow, unfollow, and read WhatsApp Channels/Newsletters"
    )]
    pub async fn whatsapp_newsletter(
        &self,
        Parameters(input): Parameters<WhatsAppNewsletterInput>,
    ) -> Result<CallToolResult, McpError> {
        let (_, client) = self
            .state
            .device_manager
            .resolve_device_with_record(input.device_id.as_deref())
            .await
            .map_err(app_err_to_mcp)?;

        let normalize_nid = |raw: &str| -> Result<String, McpError> {
            let t = raw.trim();
            if t.contains('@') {
                normalize_jid(t).map_err(app_err_to_mcp)
            } else {
                Ok(format!("{t}@newsletter"))
            }
        };

        match input.action.trim().to_ascii_lowercase().as_str() {
            "list" => {
                let list = client.list_newsletters().await.map_err(app_err_to_mcp)?;
                json_tool_result(list)
            }
            "info" => {
                let target = if let Some(nid) = input
                    .newsletter_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    normalize_nid(nid)?
                } else if let Some(inv) = input
                    .invite
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    inv.to_string()
                } else {
                    return Err(McpError::invalid_params(
                        "newsletter_id or invite is required",
                        None,
                    ));
                };
                let info = client
                    .newsletter_info(&target)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(info)
            }
            "follow" | "unfollow" => {
                let follow = input.action.trim().eq_ignore_ascii_case("follow");
                let nid = normalize_nid(require_str(&input.newsletter_id, "newsletter_id")?)?;
                client
                    .follow_newsletter(&nid, follow)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(serde_json::json!({ "newsletter_id": nid, "followed": follow }))
            }
            "messages" => {
                let nid = normalize_nid(require_str(&input.newsletter_id, "newsletter_id")?)?;
                let msgs = client
                    .newsletter_messages(&nid, input.count.unwrap_or(20), input.before)
                    .await
                    .map_err(app_err_to_mcp)?;
                json_tool_result(msgs)
            }
            other => Err(McpError::invalid_params(
                format!("unsupported whatsapp_newsletter action '{other}'"),
                None,
            )),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for WhatsAppMcpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rust-wa", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "WhatsApp Web Multi-Device MCP Server. Use whatsapp_app to inspect or create devices and webhooks, \
                 whatsapp_send to send or schedule messages, whatsapp_chat / whatsapp_message to read and act on chats, \
                 whatsapp_group for group management, whatsapp_blast / whatsapp_schedule for campaign control, \
                 whatsapp_user for contacts/profiles, and whatsapp_newsletter for channels.",
            )
    }
}
