import type {
  ApiResponse,
  AppInfo,
  AppMetrics,
  AvatarResult,
  BlastPreview,
  BlastRecipient,
  BlastSummary,
  BusinessProfileResult,
  ChatSummary,
  ContactEntry,
  DeviceInfo,
  DeviceStatus,
  DeviceWebhookConfig,
  DownloadedMedia,
  GroupInfo,
  GroupParticipant,
  GroupPhotoResult,
  HealthInfo,
  InteractiveButton,
  InteractiveCard,
  JoinRequestEntry,
  MessageItem,
  NewsletterInfoResult,
  NewsletterMessageResult,
  Paginated,
  PairCodeResult,
  PhoneCheckResult,
  PrivacySettingsResult,
  QrLoginResult,
  ScheduledSend,
  SendMessageOutcome,
  UserInfoResult,
  WebhookDelivery,
  WsTicketResult,
} from './types';

export class ApiError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.status = status;
    this.code = code;
  }
}

export function normalizePaginated<T>(
  raw: Paginated<T> | T[] | null | undefined,
  fallbackLimit = 50,
): Paginated<T> {
  if (!raw) {
    return { data: [], pagination: { limit: fallbackLimit, offset: 0, total: 0 } };
  }
  if (Array.isArray(raw)) {
    return {
      data: raw,
      pagination: { limit: raw.length || fallbackLimit, offset: 0, total: raw.length },
    };
  }
  const list = Array.isArray(raw.data) ? raw.data : [];
  return {
    data: list,
    pagination: raw.pagination ?? {
      limit: fallbackLimit,
      offset: 0,
      total: list.length,
    },
  };
}

interface RequestOptions {
  method?: string;
  deviceId?: string | null;
  body?: unknown;
  headers?: Record<string, string>;
  idempotencyKey?: string;
  signal?: AbortSignal;
}

async function request<T>(path: string, opts: RequestOptions = {}): Promise<T> {
  const headers = new Headers(opts.headers);
  if (opts.deviceId) {
    headers.set('X-Device-Id', opts.deviceId);
  }
  if (opts.idempotencyKey && opts.idempotencyKey.trim()) {
    headers.set('Idempotency-Key', opts.idempotencyKey.trim());
  }

  let fetchBody: BodyInit | undefined;
  if (opts.body instanceof FormData) {
    fetchBody = opts.body;
  } else if (opts.body !== undefined) {
    if (!headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }
    fetchBody = JSON.stringify(opts.body);
  }

  const res = await fetch(path, {
    method: opts.method ?? 'GET',
    headers,
    body: fetchBody,
    signal: opts.signal,
    credentials: 'same-origin',
  });

  const text = await res.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
  }

  if (!res.ok) {
    const errObj = (parsed && typeof parsed === 'object' ? parsed : {}) as {
      code?: string;
      message?: string;
    };
    throw new ApiError(
      res.status,
      errObj.code || `HTTP_${res.status}`,
      errObj.message || res.statusText || `Request failed (${res.status})`,
    );
  }

  if (parsed && typeof parsed === 'object' && 'results' in parsed) {
    return (parsed as ApiResponse<T>).results;
  }
  return parsed as T;
}

function qs(params: Record<string, string | number | boolean | undefined | null>): string {
  const sp = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) {
    if (v !== undefined && v !== null && v !== '') {
      sp.set(k, String(v));
    }
  }
  const s = sp.toString();
  return s ? `?${s}` : '';
}

export interface SchedulePayloadFields {
  scheduled_at?: string;
  timezone?: string;
  recurrence?: string;
  weekdays?: number[];
  day_of_month?: number;
  end_at?: string;
  occurrence_limit?: number;
}

export const api = {
  // App & Health
  getHealth: () => request<HealthInfo>('/health'),
  getAppInfo: () => request<AppInfo>('/app/info'),
  getAppMetrics: () => request<AppMetrics>('/app/metrics'),
  createWsTicket: () => request<WsTicketResult>('/ws/ticket', { method: 'POST' }),

  // Devices
  listDevices: async (): Promise<DeviceInfo[]> => {
    const res = await request<DeviceInfo[] | Paginated<DeviceInfo>>(
      '/devices?include_sender_ref=true',
    );
    return Array.isArray(res) ? res : res?.data ?? [];
  },
  createDevice: (payload: {
    device_id?: string;
    display_name?: string;
    webhook_url?: string;
    webhook_secret?: string;
    webhook_events?: string[];
    webhook_headers?: Record<string, string>;
    webhook_insecure_skip_verify?: boolean;
  }) => request<DeviceInfo>('/devices', { method: 'POST', body: payload }),
  getDevice: (id: string) => request<DeviceInfo>(`/devices/${encodeURIComponent(id)}`),
  deleteDevice: (id: string) =>
    request<unknown>(`/devices/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  loginQr: (id: string) =>
    request<QrLoginResult>(`/devices/${encodeURIComponent(id)}/login`),
  loginCode: (id: string, phone: string) =>
    request<PairCodeResult>(`/devices/${encodeURIComponent(id)}/login/code`, {
      method: 'POST',
      body: { phone },
    }),
  logoutDevice: (id: string) =>
    request<unknown>(`/devices/${encodeURIComponent(id)}/logout`, { method: 'POST' }),
  reconnectDevice: (id: string) =>
    request<unknown>(`/devices/${encodeURIComponent(id)}/reconnect`, { method: 'POST' }),
  getDeviceStatus: (id: string) =>
    request<DeviceStatus>(`/devices/${encodeURIComponent(id)}/status`),
  getDeviceWebhook: (id: string) =>
    request<DeviceWebhookConfig>(`/devices/${encodeURIComponent(id)}/webhook`),
  patchDeviceWebhook: (
    id: string,
    payload: {
      webhook_url: string | null;
      webhook_secret?: string;
      webhook_events?: string[] | string;
      webhook_headers?: Record<string, string>;
      webhook_insecure_skip_verify?: boolean;
    },
  ) =>
    request<DeviceWebhookConfig>(`/devices/${encodeURIComponent(id)}/webhook`, {
      method: 'PATCH',
      body: payload,
    }),

  // Chats
  listChats: async (
    deviceId: string,
    params: {
      limit?: number;
      offset?: number;
      search?: string;
      has_media?: boolean;
      archived?: boolean;
    } = {},
  ) => {
    const res = await request<Paginated<ChatSummary> | ChatSummary[]>(
      `/chats${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getChatMessages: async (
    deviceId: string,
    chatJid: string,
    params: {
      limit?: number;
      offset?: number;
      media_only?: boolean;
      is_from_me?: boolean;
      search?: string;
    } = {},
  ) => {
    const res = await request<Paginated<MessageItem> | MessageItem[]>(
      `/chat/${encodeURIComponent(chatJid)}/messages${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  requestChatHistory: (
    deviceId: string,
    chatJid: string,
    oldestMessageId?: string,
    oldestFromMe = false,
    count = 50,
  ) =>
    request<unknown>(`/chat/${encodeURIComponent(chatJid)}/history`, {
      method: 'POST',
      deviceId,
      body: { oldest_message_id: oldestMessageId, oldest_from_me: oldestFromMe, count },
    }),
  pinChat: (deviceId: string, chatJid: string, pinned: boolean) =>
    request<unknown>(`/chat/${encodeURIComponent(chatJid)}/pin`, {
      method: 'POST',
      deviceId,
      body: { pinned },
    }),
  archiveChat: (deviceId: string, chatJid: string, archived: boolean) =>
    request<unknown>(`/chat/${encodeURIComponent(chatJid)}/archive`, {
      method: 'POST',
      deviceId,
      body: { archived },
    }),
  readChat: (deviceId: string, chatJid: string, read: boolean) =>
    request<unknown>(`/chat/${encodeURIComponent(chatJid)}/read`, {
      method: 'POST',
      deviceId,
      body: { read },
    }),
  setChatDisappearing: (deviceId: string, chatJid: string, timer_seconds: 0 | 86400 | 604800 | 7776000) =>
    request<unknown>(`/chat/${encodeURIComponent(chatJid)}/disappearing`, {
      method: 'POST',
      deviceId,
      body: { timer_seconds },
    }),

  // Message actions
  reactMessage: (deviceId: string, messageId: string, phone: string, emoji: string) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/reaction`, {
      method: 'POST',
      deviceId,
      body: { phone, emoji },
    }),
  updateMessage: (deviceId: string, messageId: string, phone: string, message: string) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/update`, {
      method: 'POST',
      deviceId,
      body: { phone, message },
    }),
  revokeMessage: (deviceId: string, messageId: string, phone: string) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/revoke`, {
      method: 'POST',
      deviceId,
      body: { phone },
    }),
  deleteMessage: (deviceId: string, messageId: string, phone: string) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/delete`, {
      method: 'POST',
      deviceId,
      body: { phone },
    }),
  starMessage: (deviceId: string, messageId: string, phone: string, starred: boolean) =>
    request<unknown>(
      `/message/${encodeURIComponent(messageId)}/${starred ? 'star' : 'unstar'}`,
      { method: 'POST', deviceId, body: { phone } },
    ),
  pinMessage: (deviceId: string, messageId: string, phone: string, pinned: boolean) =>
    request<unknown>(
      `/message/${encodeURIComponent(messageId)}/${pinned ? 'pin' : 'unpin'}`,
      { method: 'POST', deviceId, body: pinned ? { phone, duration: 604800 } : { phone } },
    ),
  markMessageRead: (deviceId: string, messageId: string, phone: string) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/read`, {
      method: 'POST',
      deviceId,
      body: { phone },
    }),
  markMessagePlayed: (deviceId: string, messageId: string, phone: string) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/played`, {
      method: 'POST',
      deviceId,
      body: { phone },
    }),
  forwardMessage: (
    deviceId: string,
    messageId: string,
    phone: string,
    target_phone: string,
    force_reupload = false,
  ) =>
    request<unknown>(`/message/${encodeURIComponent(messageId)}/forward`, {
      method: 'POST',
      deviceId,
      body: { phone, target_phone, force_reupload },
    }),
  downloadMedia: (deviceId: string, messageId: string, chatJid?: string) =>
    request<DownloadedMedia>(
      `/message/${encodeURIComponent(messageId)}/download${qs({ chat_jid: chatJid })}`,
      { deviceId },
    ),

  // Send
  sendText: (
    deviceId: string,
    payload: {
      phone: string;
      message: string;
      reply_message_id?: string;
      mentions?: string[];
      is_forwarded?: boolean;
      duration?: number;
    } & SchedulePayloadFields,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>('/send/message', {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendMediaMultipart: (
    deviceId: string,
    kind: 'image' | 'video' | 'audio' | 'file' | 'sticker',
    formData: FormData,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>(`/send/${kind}`, {
      method: 'POST',
      deviceId,
      body: formData,
      idempotencyKey,
    }),

  sendMediaJson: (
    deviceId: string,
    kind: 'image' | 'video' | 'audio' | 'file' | 'sticker',
    payload: Record<string, unknown>,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>(`/send/${kind}`, {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendContact: (
    deviceId: string,
    payload: {
      phone: string;
      contact_name: string;
      contact_phone: string;
    } & SchedulePayloadFields,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>('/send/contact', {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendLink: (
    deviceId: string,
    payload: {
      phone: string;
      link: string;
      caption?: string;
    } & SchedulePayloadFields,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>('/send/link', {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendLocation: (
    deviceId: string,
    payload: {
      phone: string;
      latitude: number;
      longitude: number;
      name?: string;
      address?: string;
    } & SchedulePayloadFields,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>('/send/location', {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendPoll: (
    deviceId: string,
    payload: {
      phone: string;
      question: string;
      options: string[];
      max_answer?: number;
    } & SchedulePayloadFields,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>('/send/poll', {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendInteractive: (
    deviceId: string,
    payload: {
      phone: string;
      body: string;
      footer?: string;
      buttons?: InteractiveButton[];
      cards?: InteractiveCard[];
    } & SchedulePayloadFields,
    idempotencyKey?: string,
  ) =>
    request<SendMessageOutcome>('/send/interactive', {
      method: 'POST',
      deviceId,
      body: payload,
      idempotencyKey,
    }),

  sendPresence: (deviceId: string, type: 'available' | 'unavailable') =>
    request<unknown>('/send/presence', { method: 'POST', deviceId, body: { type } }),

  sendChatPresence: (deviceId: string, phone: string, action: 'start' | 'stop') =>
    request<unknown>('/send/chat-presence', {
      method: 'POST',
      deviceId,
      body: { phone, action },
    }),

  // Schedules
  listSchedules: async (
    deviceId: string,
    params: { status?: string; limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<ScheduledSend> | ScheduledSend[]>(
      `/send/schedules${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getSchedule: (deviceId: string, id: string) =>
    request<ScheduledSend>(`/send/schedules/${encodeURIComponent(id)}`, { deviceId }),
  pauseSchedule: (deviceId: string, id: string) =>
    request<ScheduledSend>(`/send/schedules/${encodeURIComponent(id)}/pause`, {
      method: 'POST',
      deviceId,
    }),
  resumeSchedule: (deviceId: string, id: string) =>
    request<ScheduledSend>(`/send/schedules/${encodeURIComponent(id)}/resume`, {
      method: 'POST',
      deviceId,
    }),
  cancelSchedule: (deviceId: string, id: string) =>
    request<ScheduledSend>(`/send/schedules/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      deviceId,
    }),

  // Blasts
  previewBlast: (deviceId: string, formData: FormData) =>
    request<BlastPreview>('/send/blasts/preview', {
      method: 'POST',
      deviceId,
      body: formData,
    }),
  createBlast: (deviceId: string, formData: FormData, idempotencyKey?: string) =>
    request<BlastSummary>('/send/blasts', {
      method: 'POST',
      deviceId,
      body: formData,
      idempotencyKey,
    }),
  listBlasts: async (
    deviceId: string,
    params: { status?: string; limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<BlastSummary> | BlastSummary[]>(
      `/send/blasts${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getBlast: (deviceId: string, id: string) =>
    request<BlastSummary>(`/send/blasts/${encodeURIComponent(id)}`, { deviceId }),
  getBlastRecipients: async (
    deviceId: string,
    id: string,
    params: { status?: string; limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<BlastRecipient> | BlastRecipient[]>(
      `/send/blasts/${encodeURIComponent(id)}/recipients${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  pauseBlast: (deviceId: string, id: string) =>
    request<BlastSummary>(`/send/blasts/${encodeURIComponent(id)}/pause`, {
      method: 'POST',
      deviceId,
    }),
  resumeBlast: (deviceId: string, id: string) =>
    request<BlastSummary>(`/send/blasts/${encodeURIComponent(id)}/resume`, {
      method: 'POST',
      deviceId,
    }),
  cancelBlast: (deviceId: string, id: string) =>
    request<BlastSummary>(`/send/blasts/${encodeURIComponent(id)}/cancel`, {
      method: 'POST',
      deviceId,
    }),

  // Groups
  listMyGroups: async (
    deviceId: string,
    params: { search?: string; limit?: number; offset?: number; participants?: boolean } = {},
  ) => {
    const res = await request<Paginated<GroupInfo> | GroupInfo[]>(
      `/user/my/groups${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getGroupInfo: (deviceId: string, groupId: string) =>
    request<GroupInfo>(`/group/info${qs({ group_id: groupId })}`, { deviceId }),
  createGroup: (deviceId: string, title: string, participants: string[]) =>
    request<GroupInfo>('/group', {
      method: 'POST',
      deviceId,
      body: { title, participants },
    }),
  getGroupParticipants: async (
    deviceId: string,
    groupId: string,
    params: { limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<GroupParticipant> | GroupParticipant[]>(
      `/group/participants${qs({ group_id: groupId, ...params })}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 100);
  },
  exportGroupParticipantsCsv: async (deviceId: string, groupId: string): Promise<Blob> => {
    const res = await fetch(
      `/group/participants/export${qs({ group_id: groupId })}`,
      {
        headers: { 'X-Device-Id': deviceId },
        credentials: 'same-origin',
      },
    );
    if (!res.ok) {
      throw new ApiError(res.status, `HTTP_${res.status}`, 'Failed to export participants CSV');
    }
    return res.blob();
  },
  mutateGroupParticipants: (
    deviceId: string,
    action: 'add' | 'remove' | 'promote' | 'demote',
    group_id: string,
    participants: string[],
  ) => {
    const path =
      action === 'add' ? '/group/participants' : `/group/participants/${action}`;
    return request<unknown>(path, {
      method: 'POST',
      deviceId,
      body: { group_id, participants },
    });
  },
  joinGroupWithLink: (deviceId: string, link: string) =>
    request<unknown>('/group/join-with-link', {
      method: 'POST',
      deviceId,
      body: { link },
    }),
  groupInfoFromLink: (deviceId: string, link: string) =>
    request<GroupInfo>(`/group/info-from-link${qs({ link })}`, { deviceId }),
  getGroupRequests: async (deviceId: string, groupId: string) => {
    const res = await request<Paginated<JoinRequestEntry> | JoinRequestEntry[]>(
      `/group/participant-requests${qs({ group_id: groupId })}`,
      { deviceId },
    );
    return normalizePaginated(res, 50);
  },
  resolveGroupRequests: (
    deviceId: string,
    group_id: string,
    participants: string[],
    approve: boolean,
  ) =>
    request<unknown>(
      `/group/participant-requests/${approve ? 'approve' : 'reject'}`,
      { method: 'POST', deviceId, body: { group_id, participants } },
    ),
  leaveGroup: (deviceId: string, group_id: string) =>
    request<unknown>('/group/leave', { method: 'POST', deviceId, body: { group_id } }),
  setGroupPhoto: (deviceId: string, formData: FormData) =>
    request<GroupPhotoResult>('/group/photo', {
      method: 'POST',
      deviceId,
      body: formData,
    }),
  setGroupName: (deviceId: string, group_id: string, name: string) =>
    request<unknown>('/group/name', { method: 'POST', deviceId, body: { group_id, name } }),
  setGroupTopic: (deviceId: string, group_id: string, topic: string) =>
    request<unknown>('/group/topic', { method: 'POST', deviceId, body: { group_id, topic } }),
  setGroupLocked: (deviceId: string, group_id: string, locked: boolean) =>
    request<unknown>('/group/locked', { method: 'POST', deviceId, body: { group_id, locked } }),
  setGroupAnnounce: (deviceId: string, group_id: string, announce: boolean) =>
    request<unknown>('/group/announce', { method: 'POST', deviceId, body: { group_id, announce } }),
  getGroupInviteLink: (deviceId: string, groupId: string, reset = false) =>
    request<{ invite_link?: string; link?: string } | string>(
      `/group/invite-link${qs({ group_id: groupId, reset })}`,
      { deviceId },
    ),

  // User, Directory & Privacy
  checkPhones: (deviceId: string, phones: string[]) =>
    request<PhoneCheckResult[]>(`/user/check${qs({ phone: phones.join(',') })}`, { deviceId }),
  getUserInfo: (deviceId: string, phone: string) =>
    request<UserInfoResult>(`/user/info${qs({ phone })}`, { deviceId }),
  getUserAvatar: (
    deviceId: string,
    phone: string,
    isPreview = false,
    isCommunity = false,
  ) =>
    request<AvatarResult>(
      `/user/avatar${qs({ phone, is_preview: isPreview, is_community: isCommunity })}`,
      { deviceId },
    ),
  setUserAvatar: (deviceId: string, formData: FormData) =>
    request<unknown>('/user/avatar', {
      method: 'POST',
      deviceId,
      body: formData,
    }),
  setPushName: (deviceId: string, push_name: string) =>
    request<unknown>('/user/pushname', {
      method: 'POST',
      deviceId,
      body: { push_name },
    }),
  getBusinessProfile: (deviceId: string, phone: string) =>
    request<BusinessProfileResult>(`/user/business-profile${qs({ phone })}`, { deviceId }),
  getMyPrivacy: (deviceId: string) =>
    request<PrivacySettingsResult>('/user/my/privacy', { deviceId }),
  listContacts: async (
    deviceId: string,
    params: { limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<ContactEntry> | ContactEntry[]>(
      `/user/my/contacts${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getMyContactsDetailed: async (
    deviceId: string,
    params: { search?: string; limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<ContactEntry> | ContactEntry[]>(
      `/user/my/contacts/detailed${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getMyBlocklist: async (
    deviceId: string,
    params: { limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<string> | string[]>(
      `/user/my/blocklist${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  blockUser: (deviceId: string, phone: string) =>
    request<unknown>('/user/block', { method: 'POST', deviceId, body: { phone } }),
  unblockUser: (deviceId: string, phone: string) =>
    request<unknown>('/user/unblock', { method: 'POST', deviceId, body: { phone } }),
  subscribePresence: (deviceId: string, phone: string) =>
    request<unknown>('/user/presence/subscribe', { method: 'POST', deviceId, body: { phone } }),

  // Newsletters / Channels
  listMyNewsletters: async (
    deviceId: string,
    params: { limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<NewsletterInfoResult> | NewsletterInfoResult[]>(
      `/user/my/newsletters${qs(params)}`,
      { deviceId },
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  getNewsletterInfo: (
    deviceId: string,
    params: { newsletter_id?: string; invite?: string },
  ) => request<NewsletterInfoResult>(`/newsletter/info${qs(params)}`, { deviceId }),
  getNewsletterMessages: (
    deviceId: string,
    params: { newsletter_id: string; count?: number; before?: number },
  ) => request<NewsletterMessageResult[]>(`/newsletter/messages${qs(params)}`, { deviceId }),
  followNewsletter: (deviceId: string, newsletter_id: string) =>
    request<unknown>('/newsletter/follow', {
      method: 'POST',
      deviceId,
      body: { newsletter_id },
    }),
  unfollowNewsletter: (deviceId: string, newsletter_id: string) =>
    request<unknown>('/newsletter/unfollow', {
      method: 'POST',
      deviceId,
      body: { newsletter_id },
    }),

  // Webhooks
  listWebhookDeliveries: async (
    params: { device_id?: string; status?: string; limit?: number; offset?: number } = {},
  ) => {
    const res = await request<Paginated<WebhookDelivery> | WebhookDelivery[]>(
      `/webhooks/deliveries${qs(params)}`,
    );
    return normalizePaginated(res, params.limit ?? 50);
  },
  testWebhook: (deviceId: string | null, payload: { url?: string; secret?: string }) =>
    request<WebhookDelivery>('/webhooks/test', {
      method: 'POST',
      deviceId,
      body: payload,
    }),
  replayWebhookDelivery: (id: string) =>
    request<WebhookDelivery>(`/webhooks/deliveries/${encodeURIComponent(id)}/replay`, {
      method: 'POST',
    }),
};
