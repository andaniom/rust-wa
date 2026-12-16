use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use tokio::sync::broadcast;

use crate::domain::{
    AvatarResult, BackendEvent, BusinessProfileResult, ChatPresenceAction, ContactEntry,
    DeviceStatusSnapshot, DownloadedMedia, GroupInfoResult, JoinRequestEntry, MediaDownloadRef,
    MessageTargetContext, NewsletterInfoResult, NewsletterMessageResult, ParticipantAction,
    ParticipantActionOutcome, PhoneCheckResult, PrivacySettingsResult, QrLoginResponse,
    SendContactCmd, SendInteractiveCmd, SendLinkCmd, SendLocationCmd, SendMediaCmd,
    SendMessageOutcome, SendPollCmd, SendTextCmd, UserInfoResult,
};
use crate::error::AppError;

#[async_trait]
pub trait WhatsAppBackend: Send + Sync {
    /// Initialize or restore a device handle with its isolated session storage path.
    async fn create_device_client(
        &self,
        device_id: &str,
        session_db_path: &Path,
        event_tx: broadcast::Sender<BackendEvent>,
    ) -> Result<Arc<dyn DeviceClient>, AppError>;
}

#[async_trait]
pub trait DeviceClient: Send + Sync {
    fn device_id(&self) -> &str;
    async fn status(&self) -> DeviceStatusSnapshot;
    async fn login_qr(&self) -> Result<QrLoginResponse, AppError>;
    async fn login_with_code(&self, phone: &str) -> Result<String, AppError>;
    async fn logout(&self) -> Result<(), AppError>;
    async fn reconnect(&self) -> Result<(), AppError>;
    async fn shutdown(&self) -> Result<(), AppError>;

    // Messaging
    async fn send_text(&self, req: SendTextCmd) -> Result<SendMessageOutcome, AppError>;
    async fn send_media(&self, req: SendMediaCmd) -> Result<SendMessageOutcome, AppError>;
    async fn send_contact(&self, req: SendContactCmd) -> Result<SendMessageOutcome, AppError>;
    async fn send_link(&self, req: SendLinkCmd) -> Result<SendMessageOutcome, AppError>;
    async fn send_location(&self, req: SendLocationCmd) -> Result<SendMessageOutcome, AppError>;
    async fn send_poll(&self, req: SendPollCmd) -> Result<SendMessageOutcome, AppError>;
    async fn send_interactive(
        &self,
        req: SendInteractiveCmd,
    ) -> Result<SendMessageOutcome, AppError>;
    async fn send_presence(&self, available: bool) -> Result<(), AppError>;
    async fn send_chat_presence(
        &self,
        chat_jid: &str,
        action: ChatPresenceAction,
    ) -> Result<(), AppError>;

    // Message Actions
    async fn revoke_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        ctx: MessageTargetContext,
    ) -> Result<SendMessageOutcome, AppError>;
    async fn delete_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError>;
    async fn react_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        emoji: &str,
        ctx: MessageTargetContext,
    ) -> Result<SendMessageOutcome, AppError>;
    async fn update_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        new_text: &str,
    ) -> Result<SendMessageOutcome, AppError>;
    async fn mark_read(
        &self,
        chat_jid: &str,
        message_ids: Vec<String>,
        participant: Option<&str>,
    ) -> Result<(), AppError>;
    async fn mark_played(
        &self,
        chat_jid: &str,
        message_id: &str,
        participant: Option<&str>,
    ) -> Result<(), AppError>;
    async fn star_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        starred: bool,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError>;
    async fn pin_message(
        &self,
        chat_jid: &str,
        message_id: &str,
        pinned: bool,
        duration_secs: Option<u32>,
        ctx: MessageTargetContext,
    ) -> Result<(), AppError>;
    async fn download_media(
        &self,
        media_ref: MediaDownloadRef,
    ) -> Result<DownloadedMedia, AppError>;

    // User & Contacts
    async fn user_info(&self, phone_or_jid: &str) -> Result<UserInfoResult, AppError>;
    async fn user_avatar(
        &self,
        phone_or_jid: &str,
        is_preview: bool,
        is_community: bool,
    ) -> Result<AvatarResult, AppError>;
    async fn set_avatar(&self, image_bytes: Bytes) -> Result<(), AppError>;
    async fn set_push_name(&self, name: &str) -> Result<(), AppError>;
    async fn privacy_settings(&self) -> Result<PrivacySettingsResult, AppError>;
    async fn check_phones(&self, phones: Vec<String>) -> Result<Vec<PhoneCheckResult>, AppError>;
    async fn business_profile(&self, phone_or_jid: &str)
    -> Result<BusinessProfileResult, AppError>;
    async fn list_contacts(&self) -> Result<Vec<ContactEntry>, AppError>;
    async fn list_blocklist(&self) -> Result<Vec<String>, AppError>;
    async fn set_block(&self, jid: &str, blocked: bool) -> Result<(), AppError>;
    async fn subscribe_presence(&self, jid: &str) -> Result<(), AppError>;

    // Chats
    async fn set_chat_read(&self, chat_jid: &str, read: bool) -> Result<(), AppError>;
    async fn set_chat_pin(&self, chat_jid: &str, pinned: bool) -> Result<(), AppError>;
    async fn set_chat_archive(&self, chat_jid: &str, archived: bool) -> Result<(), AppError>;
    async fn set_chat_disappearing(
        &self,
        chat_jid: &str,
        duration_secs: u32,
    ) -> Result<(), AppError>;
    async fn request_chat_history(
        &self,
        chat_jid: &str,
        oldest_msg_id: &str,
        oldest_from_me: bool,
        count: u32,
    ) -> Result<(), AppError>;

    // Groups
    async fn list_joined_groups(
        &self,
        with_participants: bool,
    ) -> Result<Vec<GroupInfoResult>, AppError>;
    async fn group_info(&self, group_jid: &str) -> Result<GroupInfoResult, AppError>;
    async fn create_group(
        &self,
        title: &str,
        participants: Vec<String>,
    ) -> Result<GroupInfoResult, AppError>;
    async fn update_group_participants(
        &self,
        group_jid: &str,
        participants: Vec<String>,
        action: ParticipantAction,
    ) -> Result<Vec<ParticipantActionOutcome>, AppError>;
    async fn join_group_with_link(&self, link_or_code: &str) -> Result<String, AppError>;
    async fn group_info_from_link(&self, link_or_code: &str) -> Result<GroupInfoResult, AppError>;
    async fn group_participant_requests(
        &self,
        group_jid: &str,
    ) -> Result<Vec<JoinRequestEntry>, AppError>;
    async fn resolve_group_requests(
        &self,
        group_jid: &str,
        participants: Vec<String>,
        approve: bool,
    ) -> Result<(), AppError>;
    async fn leave_group(&self, group_jid: &str) -> Result<(), AppError>;
    async fn set_group_photo(
        &self,
        group_jid: &str,
        image_bytes: Option<Bytes>,
    ) -> Result<Option<String>, AppError>;
    async fn set_group_name(&self, group_jid: &str, name: &str) -> Result<(), AppError>;
    async fn set_group_topic(&self, group_jid: &str, topic: &str) -> Result<(), AppError>;
    async fn set_group_locked(&self, group_jid: &str, locked: bool) -> Result<(), AppError>;
    async fn set_group_announce(&self, group_jid: &str, announce: bool) -> Result<(), AppError>;
    async fn group_invite_link(&self, group_jid: &str, reset: bool) -> Result<String, AppError>;

    // Newsletters
    async fn list_newsletters(&self) -> Result<Vec<NewsletterInfoResult>, AppError>;
    async fn newsletter_info(&self, jid_or_invite: &str) -> Result<NewsletterInfoResult, AppError>;
    async fn follow_newsletter(&self, jid: &str, follow: bool) -> Result<(), AppError>;
    async fn newsletter_messages(
        &self,
        jid: &str,
        count: u32,
        before_server_id: Option<u64>,
    ) -> Result<Vec<NewsletterMessageResult>, AppError>;
}
