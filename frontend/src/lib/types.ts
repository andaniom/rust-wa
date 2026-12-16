export type NavTab =
  | 'devices'
  | 'chats'
  | 'send'
  | 'groups'
  | 'blast'
  | 'webhooks';

export interface ApiResponse<T> {
  code: string;
  message: string;
  results: T;
}

export interface PaginationMeta {
  limit: number;
  offset: number;
  total: number;
}

export interface Paginated<T> {
  data: T[];
  pagination: PaginationMeta;
}

export interface DeviceInfo {
  device_id: string;
  display_name: string;
  jid: string;
  ad_jid: string;
  push_name: string;
  is_connected: boolean;
  is_logged_in: boolean;
  webhook_url?: string | null;
  webhook_secret_set: boolean;
  sender_ref?: string;
  created_at?: string;
  updated_at?: string;
}

export interface DeviceStatus {
  device_id: string;
  is_connected: boolean;
  is_logged_in: boolean;
  jid: string;
  ad_jid: string;
  push_name: string;
}

export interface QrLoginResult {
  device_id: string;
  qr_code: string;
  qr_link?: string;
  qr_image_base64?: string;
  qr_duration?: number;
  expires_in_secs?: number;
}

export interface PairCodeResult {
  device_id: string;
  pair_code: string;
}

export interface DeviceWebhookConfig {
  device_id?: string;
  webhook_url: string | null;
  webhook_secret_set?: boolean;
  webhook_events: string | string[];
  webhook_headers_set?: boolean;
  webhook_header_names?: string[];
  webhook_insecure_skip_verify: boolean;
}

export interface ChatSummary {
  jid: string;
  device_id: string;
  name: string;
  last_message_time: string;
  ephemeral_expiration: number;
  archived: boolean;
  pinned: boolean;
  unread_count: number;
}

export interface MessageReaction {
  reactor_jid: string;
  emoji: string;
  is_from_me: boolean;
  timestamp: string;
}

export interface MessageEdit {
  edit_event_id?: string;
  editor?: string;
  previous_content?: string;
  new_content: string;
  edited_at: string;
}

export interface MessageItem {
  id: string;
  chat_jid: string;
  device_id?: string;
  sender: string;
  sender_name: string;
  content: string;
  timestamp: string;
  is_from_me: boolean;
  is_starred: boolean;
  is_pinned: boolean;
  is_revoked: boolean;
  media_type: string;
  filename: string;
  mime_type: string;
  file_length: number;
  context?: Record<string, unknown> | string | null;
  reactions?: MessageReaction[];
  edits?: MessageEdit[];
}

export interface DownloadedMedia {
  message_id: string;
  chat_jid: string;
  media_type: string;
  mime_type: string;
  filename: string;
  file_length: number;
  data_base64: string;
}

export interface SendMessageOutcome {
  message_id?: string;
  status?: string;
  chat_jid?: string;
  timestamp?: string;
  schedule_id?: string;
  next_run_at?: string;
  [key: string]: unknown;
}

export interface InteractiveButton {
  id: string;
  title: string;
}

export interface InteractiveCard {
  title: string;
  body?: string;
  footer?: string;
  image_url?: string;
  buttons: InteractiveButton[];
}

export interface GroupParticipant {
  jid: string;
  is_admin: boolean;
  is_super_admin: boolean;
  display_name?: string | null;
}

export interface GroupInfo {
  jid: string;
  name: string;
  topic?: string | null;
  owner_jid?: string | null;
  is_locked?: boolean;
  is_announce?: boolean;
  is_ephemeral?: boolean;
  ephemeral_expiration?: number;
  participant_count?: number;
  participants?: GroupParticipant[];
}

export interface GroupPhotoResult {
  group_id: string;
  picture_id?: string | null;
}

export interface JoinRequestEntry {
  jid: string;
  requested_at?: string;
}

export interface UserInfoResult {
  jid: string;
  verified_name?: string | null;
  status?: string | null;
  picture_id?: string | null;
  devices: string[];
}

export interface AvatarResult {
  url: string;
  id: string;
  type: string;
}

export interface PrivacySettingsResult {
  group_add: string;
  last_seen: string;
  status: string;
  profile: string;
  read_receipts: string;
}

export interface PhoneCheckResult {
  query: string;
  is_on_whatsapp: boolean;
  jid?: string | null;
}

export interface BusinessProfileResult {
  jid: string;
  address?: string | null;
  description?: string | null;
  email?: string | null;
  website?: string | null;
  category?: string | null;
}

export interface ContactEntry {
  jid: string;
  name?: string | null;
  push_name?: string | null;
  phone?: string | null;
}

export interface NewsletterInfoResult {
  jid: string;
  name: string;
  description?: string | null;
  subscriber_count: number;
  verification?: string | null;
  invite_code?: string | null;
  state?: string | null;
  role?: string | null;
}

export interface NewsletterMessageResult {
  server_id: number;
  timestamp: string;
  message_type: string;
  text?: string | null;
  views: number;
  reactions_count: number;
}

export interface BlastPreviewRow {
  row_num: number;
  phone: string;
  resolved_jid: string;
  rendered_message: string;
}

export interface BlastPreview {
  total_recipients: number;
  skipped_duplicates: number;
  preview: BlastPreviewRow[];
  sender_ref: string;
}

export interface BlastSummary {
  id: string;
  device_id: string;
  account: string;
  name: string;
  message_type: string;
  interval_seconds: number;
  scheduled_at: string;
  status: 'queued' | 'running' | 'paused' | 'completed' | 'cancelled' | 'failed' | string;
  last_error: string;
  pending: number;
  sending: number;
  sent: number;
  failed: number;
  unknown: number;
  cancelled: number;
  created_at: string;
  updated_at: string;
}

export interface BlastRecipient {
  blast_id: string;
  row_num: number;
  phone: string;
  resolved_jid: string | null;
  message: string;
  status: string;
  message_id: string;
  last_error: string;
  sent_at: string | null;
}

export interface ScheduledSend {
  id: string;
  device_id: string;
  account: string;
  recipient: string;
  message_type: string;
  payload_json: string;
  scheduled_at: string;
  timezone: string;
  recurrence: string;
  weekdays_json?: string;
  day_of_month?: number | null;
  end_at?: string | null;
  occurrences_sent: number;
  occurrence_limit: number | null;
  status: string;
  pending_message_id?: string;
  attempts?: number;
  last_error: string;
  next_run_at: string;
  created_at: string;
  updated_at?: string;
}

export interface WebhookDelivery {
  id: string;
  device_id: string;
  event_type: string;
  target_url: string;
  payload_json: string;
  status: 'pending' | 'delivered' | 'failed' | string;
  attempts: number;
  max_attempts: number;
  http_status: number | null;
  response_body: string;
  last_error: string;
  next_attempt_at: string;
  delivered_at: string | null;
  created_at: string;
}

export interface AppInfo {
  version: string;
  blast_sends: boolean;
  max_file_size: number;
  devices_count: number;
}

export interface HealthInfo {
  status: string;
  version: string;
  uptime_secs: number;
}

export interface AppMetrics {
  uptime_secs: number;
  devices: {
    total: number;
    connected: number;
    logged_in: number;
  };
  messages: {
    total: number;
    sent: number;
    received: number;
  };
  webhooks: {
    pending: number;
    delivered: number;
    failed: number;
  };
  blasts: {
    active: number;
    queued: number;
  };
  media_downloads_total?: number;
  memory_bytes: number;
}

export interface WsTicketResult {
  ticket: string;
  expires_in_secs: number;
}

export interface WsEnvelope {
  event: string;
  device_id: string;
  device_jid?: string;
  timestamp: string;
  payload: Record<string, unknown>;
}

export interface ToastItem {
  id: string;
  kind: 'success' | 'error' | 'info';
  title: string;
  detail?: string;
}
