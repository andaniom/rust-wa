pub mod blast;
pub mod chat;
pub mod devices;
pub mod group;
pub mod health;
pub mod message;
pub mod newsletter;
pub mod schedule;
pub mod send;
pub mod user;
pub mod webhook;
pub mod ws;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::routing::{get, post};

use crate::state::AppState;

pub fn api_routes(state: &AppState) -> Router<AppState> {
    let max_file_size = state.config.max_file_size;

    let upload_routes = Router::new()
        .route("/send/image", post(send::send_image))
        .route("/send/video", post(send::send_video))
        .route("/send/audio", post(send::send_audio))
        .route("/send/file", post(send::send_file))
        .route("/send/sticker", post(send::send_sticker))
        .route("/send/blasts/preview", post(blast::preview_blast))
        .route(
            "/send/blasts",
            post(blast::create_blast).get(blast::list_blasts),
        )
        .route("/send/blasts/{id}", get(blast::get_blast))
        .route(
            "/send/blasts/{id}/recipients",
            get(blast::list_blast_recipients),
        )
        .route("/send/blasts/{id}/pause", post(blast::pause_blast))
        .route("/send/blasts/{id}/resume", post(blast::resume_blast))
        .route("/send/blasts/{id}/cancel", post(blast::cancel_blast))
        .route("/user/avatar", get(user::user_avatar).post(user::set_avatar))
        .route("/group/photo", post(group::set_group_photo))
        .layer(DefaultBodyLimit::max(max_file_size));

    let send_json_routes = Router::new()
        .route("/send/message", post(send::send_message))
        .route("/send/contact", post(send::send_contact))
        .route("/send/link", post(send::send_link))
        .route("/send/location", post(send::send_location))
        .route("/send/poll", post(send::send_poll))
        .route("/send/interactive", post(send::send_interactive))
        .route("/send/presence", post(send::send_presence))
        .route("/send/chat-presence", post(send::send_chat_presence))
        .layer(DefaultBodyLimit::max(max_file_size));

    Router::new()
        // Health & Meta
        .route("/health", get(health::health))
        .route("/app/info", get(health::app_info))
        .route("/app/metrics", get(health::app_metrics))
        .route("/metrics", get(health::prometheus_metrics))
        // Devices
        .route(
            "/devices",
            get(devices::list_devices).post(devices::create_device),
        )
        .route(
            "/devices/{device_id}",
            get(devices::get_device).delete(devices::delete_device),
        )
        .route("/devices/{device_id}/login", get(devices::login_qr))
        .route("/devices/{device_id}/login/code", post(devices::login_code))
        .route("/devices/{device_id}/logout", post(devices::logout_device))
        .route(
            "/devices/{device_id}/reconnect",
            post(devices::reconnect_device),
        )
        .route("/devices/{device_id}/status", get(devices::device_status))
        .route(
            "/devices/{device_id}/webhook",
            get(devices::get_device_webhook).patch(devices::patch_device_webhook),
        )
        // Send & Blasts (with max_file_size body limit)
        .merge(upload_routes)
        .merge(send_json_routes)
        // Schedules
        .route("/send/schedules", get(schedule::list_schedules))
        .route(
            "/send/schedules/{schedule_id}",
            get(schedule::get_schedule),
        )
        .route(
            "/send/schedules/{schedule_id}/pause",
            post(schedule::pause_schedule),
        )
        .route(
            "/send/schedules/{schedule_id}/resume",
            post(schedule::resume_schedule),
        )
        .route(
            "/send/schedules/{schedule_id}/cancel",
            post(schedule::cancel_schedule),
        )
        // Message actions
        .route(
            "/message/{message_id}/revoke",
            post(message::revoke_message),
        )
        .route(
            "/message/{message_id}/delete",
            post(message::delete_message),
        )
        .route(
            "/message/{message_id}/reaction",
            post(message::react_message),
        )
        .route(
            "/message/{message_id}/update",
            post(message::update_message),
        )
        .route("/message/{message_id}/read", post(message::read_message))
        .route(
            "/message/{message_id}/played",
            post(message::played_message),
        )
        .route("/message/{message_id}/star", post(message::star_message))
        .route(
            "/message/{message_id}/unstar",
            post(message::unstar_message),
        )
        .route("/message/{message_id}/pin", post(message::pin_message))
        .route("/message/{message_id}/unpin", post(message::unpin_message))
        .route(
            "/message/{message_id}/forward",
            post(message::forward_message),
        )
        .route(
            "/message/{message_id}/download",
            get(message::download_media),
        )
        // User
        .route("/user/info", get(user::user_info))
        .route("/user/pushname", post(user::set_push_name))
        .route("/user/my/privacy", get(user::my_privacy))
        .route("/user/my/groups", get(user::my_groups))
        .route("/user/my/newsletters", get(user::my_newsletters))
        .route("/user/my/contacts", get(user::my_contacts))
        .route(
            "/user/my/contacts/detailed",
            get(user::my_contacts_detailed),
        )
        .route("/user/my/blocklist", get(user::my_blocklist))
        .route("/user/block", post(user::block_user))
        .route("/user/unblock", post(user::unblock_user))
        .route("/user/check", get(user::check_user))
        .route("/user/business-profile", get(user::business_profile))
        .route(
            "/user/presence/subscribe",
            post(user::subscribe_presence),
        )
        // Chats
        .route("/chats", get(chat::list_chats))
        .route(
            "/chat/{chat_jid}/messages",
            get(chat::list_chat_messages),
        )
        .route(
            "/chat/{chat_jid}/history",
            post(chat::request_chat_history),
        )
        .route("/chat/{chat_jid}/pin", post(chat::pin_chat))
        .route(
            "/chat/{chat_jid}/disappearing",
            post(chat::set_chat_disappearing),
        )
        .route("/chat/{chat_jid}/archive", post(chat::archive_chat))
        .route("/chat/{chat_jid}/read", post(chat::read_chat))
        // Groups
        .route("/group/info", get(group::group_info))
        .route("/group", post(group::create_group))
        .route("/group/participants", get(group::group_participants).post(group::add_group_participants))
        .route(
            "/group/participants/export",
            get(group::export_group_participants),
        )
        .route(
            "/group/participants/remove",
            post(group::remove_group_participants),
        )
        .route(
            "/group/participants/promote",
            post(group::promote_group_participants),
        )
        .route(
            "/group/participants/demote",
            post(group::demote_group_participants),
        )
        .route(
            "/group/join-with-link",
            post(group::join_group_with_link),
        )
        .route("/group/info-from-link", get(group::group_info_from_link))
        .route(
            "/group/participant-requests",
            get(group::group_participant_requests),
        )
        .route(
            "/group/participant-requests/approve",
            post(group::approve_group_requests),
        )
        .route(
            "/group/participant-requests/reject",
            post(group::reject_group_requests),
        )
        .route("/group/leave", post(group::leave_group))
        .route("/group/name", post(group::set_group_name))
        .route("/group/topic", post(group::set_group_topic))
        .route("/group/locked", post(group::set_group_locked))
        .route("/group/announce", post(group::set_group_announce))
        .route("/group/invite-link", get(group::group_invite_link))
        // Newsletters
        .route("/newsletter/follow", post(newsletter::follow_newsletter))
        .route(
            "/newsletter/unfollow",
            post(newsletter::unfollow_newsletter),
        )
        .route("/newsletter/info", get(newsletter::newsletter_info))
        .route(
            "/newsletter/messages",
            get(newsletter::newsletter_messages),
        )
        // Webhooks Ops
        .route("/webhooks/deliveries", get(webhook::list_deliveries))
        .route("/webhooks/test", post(webhook::test_webhook))
        .route(
            "/webhooks/deliveries/{id}/replay",
            post(webhook::replay_delivery),
        )
        // WebSocket
        .route("/ws/ticket", post(ws::create_ws_ticket))
        .route("/ws", get(ws::ws_handler))
}
