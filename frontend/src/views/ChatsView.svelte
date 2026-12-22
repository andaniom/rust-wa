<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import {
    disappearingLabel,
    formatBytes,
    formatTime,
    shortJid,
  } from '../lib/format';
  import type { ChatSummary, DownloadedMedia, MessageItem } from '../lib/types';

  let chats = $state<ChatSummary[]>([]);
  let chatsLoading = $state(false);
  let search = $state('');
  let showArchived = $state(false);
  let selectedChat = $state<ChatSummary | null>(null);
  let mobileShowThread = $state(false);

  let messages = $state<MessageItem[]>([]);
  let messagesLoading = $state(false);
  let msgSearch = $state('');
  let mediaOnly = $state(false);

  // Composer
  let draftText = $state('');
  let sending = $state(false);
  let replyTarget = $state<MessageItem | null>(null);
  let editTarget = $state<MessageItem | null>(null);
  let mediaKind = $state<'image' | 'video' | 'audio' | 'file'>('image');
  let mediaFile = $state<File | null>(null);
  let fileInputEl = $state<HTMLInputElement | null>(null);

  // Accessible message action menus & popovers
  let openActionMsgId = $state<string | null>(null);
  let reactTargetId = $state<string | null>(null);
  let forwardTarget = $state<MessageItem | null>(null);
  let forwardPhone = $state('');
  let forwardForceReupload = $state(false);
  let mediaPreview = $state<DownloadedMedia | null>(null);
  let downloadingId = $state<string | null>(null);

  // Live WS ack & presence state
  let ackMap = $state<Record<string, string>>({});
  let chatPresenceByChat = $state<Record<string, { state: string; from: string; media: string }>>({});
  let presenceByJid = $state<Record<string, { unavailable: boolean; last_seen: string | null }>>({});
  let typingTimers = new Map<string, ReturnType<typeof setTimeout>>();

  const reactionChoices: Array<{ label: string; value: string }> = [
    { label: '+1', value: '\u{1F44D}' },
    { label: 'Heart', value: '\u{2764}\u{FE0F}' },
    { label: 'Laugh', value: '\u{1F602}' },
    { label: 'Wow', value: '\u{1F62E}' },
    { label: 'Thanks', value: '\u{1F64F}' },
    { label: 'Fire', value: '\u{1F525}' },
  ];

  $effect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        openActionMsgId = null;
        reactTargetId = null;
        forwardTarget = null;
        mediaPreview = null;
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });

  async function loadChats() {
    const devId = appStore.activeDeviceId;
    if (!devId) {
      chats = [];
      selectedChat = null;
      return;
    }
    chatsLoading = true;
    try {
      const res = await api.listChats(devId, {
        limit: 100,
        search: search.trim() || undefined,
        archived: showArchived,
      });
      chats = res.data;
      if (selectedChat) {
        const refreshed = res.data.find((c) => c.jid === selectedChat?.jid);
        if (refreshed) selectedChat = refreshed;
      } else if (res.data.length > 0) {
        selectedChat = res.data[0];
      }
    } catch (err) {
      appStore.notifyError('Failed to load chats', err instanceof Error ? err.message : String(err));
    } finally {
      chatsLoading = false;
    }
  }

  async function loadMessages() {
    const devId = appStore.activeDeviceId;
    const chat = selectedChat;
    if (!devId || !chat) {
      messages = [];
      return;
    }
    messagesLoading = true;
    try {
      const res = await api.getChatMessages(devId, chat.jid, {
        limit: 100,
        search: msgSearch.trim() || undefined,
        media_only: mediaOnly ? true : undefined,
      });
      messages = [...res.data].sort((a, b) => a.timestamp.localeCompare(b.timestamp));
    } catch (err) {
      appStore.notifyError(
        'Failed to load messages',
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      messagesLoading = false;
    }
  }

  async function handleSend(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    const chat = selectedChat;
    if (!devId || !chat) return;

    if (editTarget) {
      if (!draftText.trim()) return;
      sending = true;
      try {
        await api.updateMessage(devId, editTarget.id, chat.jid, draftText.trim());
        appStore.notifySuccess('Message updated');
        editTarget = null;
        draftText = '';
        await loadMessages();
        await loadChats();
      } catch (err) {
        appStore.notifyError('Edit failed', err instanceof Error ? err.message : String(err));
      } finally {
        sending = false;
      }
      return;
    }

    if (mediaFile) {
      sending = true;
      try {
        const fd = new FormData();
        fd.set('phone', chat.jid);
        fd.set(mediaKind, mediaFile);
        fd.set('compress', 'true');
        if (replyTarget?.id) fd.set('reply_message_id', replyTarget.id);
        if (draftText.trim()) fd.set('caption', draftText.trim());
        await api.sendMediaMultipart(devId, mediaKind, fd);
        draftText = '';
        mediaFile = null;
        if (fileInputEl) fileInputEl.value = '';
        replyTarget = null;
        await loadMessages();
        await loadChats();
      } catch (err) {
        appStore.notifyError('Media send failed', err instanceof Error ? err.message : String(err));
      } finally {
        sending = false;
      }
      return;
    }

    if (!draftText.trim()) return;
    sending = true;
    try {
      await api.sendText(devId, {
        phone: chat.jid,
        message: draftText.trim(),
        reply_message_id: replyTarget?.id,
      });
      draftText = '';
      replyTarget = null;
      await loadMessages();
      await loadChats();
    } catch (err) {
      appStore.notifyError('Send failed', err instanceof Error ? err.message : String(err));
    } finally {
      sending = false;
    }
  }

  async function handleReact(msg: MessageItem, emoji: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    reactTargetId = null;
    openActionMsgId = null;
    try {
      await api.reactMessage(devId, msg.id, msg.chat_jid, emoji);
      await loadMessages();
    } catch (err) {
      appStore.notifyError('Reaction failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function handleDownload(msg: MessageItem) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    downloadingId = msg.id;
    try {
      const dl = await api.downloadMedia(devId, msg.id, msg.chat_jid);
      if (dl.mime_type.startsWith('image/')) {
        mediaPreview = dl;
      } else {
        const bin = atob(dl.data_base64);
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
        const blob = new Blob([bytes], { type: dl.mime_type || 'application/octet-stream' });
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = dl.filename || `${msg.id}.bin`;
        a.click();
        URL.revokeObjectURL(url);
      }
    } catch (err) {
      appStore.notifyError('Download failed', err instanceof Error ? err.message : String(err));
    } finally {
      downloadingId = null;
    }
  }

  async function handleAction(
    fn: () => Promise<unknown>,
    label: string,
    refreshMessages = true,
  ) {
    openActionMsgId = null;
    try {
      await fn();
      appStore.notifySuccess(label);
      if (refreshMessages) await loadMessages();
      await loadChats();
    } catch (err) {
      appStore.notifyError(`${label} failed`, err instanceof Error ? err.message : String(err));
    }
  }

  async function handleDisappearingChange(chat: ChatSummary, rawVal: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    const val = Number(rawVal) as 0 | 86400 | 604800 | 7776000;
    await handleAction(
      () => api.setChatDisappearing(devId, chat.jid, val),
      val === 0 ? 'Disappearing timer disabled' : `Disappearing timer set to ${disappearingLabel(val)}`,
      false,
    );
  }

  async function submitForward(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId || !forwardTarget || !forwardPhone.trim()) return;
    try {
      await api.forwardMessage(
        devId,
        forwardTarget.id,
        forwardTarget.chat_jid,
        forwardPhone.trim(),
        forwardForceReupload,
      );
      appStore.notifySuccess('Message forwarded');
      forwardTarget = null;
      forwardPhone = '';
      forwardForceReupload = false;
    } catch (err) {
      appStore.notifyError('Forward failed', err instanceof Error ? err.message : String(err));
    }
  }

  function contextQuoteText(ctx: MessageItem['context']): string | null {
    if (!ctx) return null;
    let obj: Record<string, unknown> | null = null;
    if (typeof ctx === 'string') {
      try {
        obj = JSON.parse(ctx) as Record<string, unknown>;
      } catch {
        return null;
      }
    } else {
      obj = ctx;
    }
    if (!obj) return null;
    return (
      (obj.quoted_body as string) ||
      (obj.quoted_message_id as string) ||
      (obj.reply_message_id as string) ||
      null
    );
  }

  $effect(() => {
    void appStore.activeDeviceId;
    selectedChat = null;
    mobileShowThread = false;
    ackMap = {};
    chatPresenceByChat = {};
    presenceByJid = {};
    void loadChats();
  });

  $effect(() => {
    void selectedChat?.jid;
    openActionMsgId = null;
    reactTargetId = null;
    void loadMessages();
  });

  $effect(() => {
    const unsub = appStore.onWsEvent((env) => {
      if (!appStore.activeDeviceId || env.device_id !== appStore.activeDeviceId) return;
      if (
        env.event === 'message' ||
        env.event === 'message.reaction' ||
        env.event === 'message.revoked' ||
        env.event === 'message.edited' ||
        env.event === 'message.deleted'
      ) {
        const chatId = (env.payload?.chat_id as string) || (env.payload?.chat_jid as string);
        void loadChats();
        if (selectedChat && (!chatId || chatId === selectedChat.jid)) {
          void loadMessages();
        }
      } else if (env.event === 'message.ack') {
        const ids = Array.isArray(env.payload?.message_ids)
          ? (env.payload.message_ids as string[])
          : [];
        const ackType = String(env.payload?.ack_type ?? '').toLowerCase();
        if (ids.length > 0 && ackType) {
          const next = { ...ackMap };
          for (const id of ids) {
            next[id] = ackType;
          }
          ackMap = next;
        }
      } else if (env.event === 'chat_presence') {
        const chatId = (env.payload?.chat_id as string) || '';
        const st = String(env.payload?.state ?? '').toLowerCase();
        const from = String(env.payload?.from ?? '');
        const media = String(env.payload?.media ?? '');
        if (chatId) {
          const existing = typingTimers.get(chatId);
          if (existing) clearTimeout(existing);
          if (st === 'paused' || st === 'stop' || !st) {
            const copy = { ...chatPresenceByChat };
            delete copy[chatId];
            chatPresenceByChat = copy;
          } else {
            chatPresenceByChat = { ...chatPresenceByChat, [chatId]: { state: st, from, media } };
            typingTimers.set(
              chatId,
              setTimeout(() => {
                const copy = { ...chatPresenceByChat };
                delete copy[chatId];
                chatPresenceByChat = copy;
              }, 10000),
            );
          }
        }
      } else if (env.event === 'presence') {
        const from = String(env.payload?.from ?? '');
        if (from) {
          presenceByJid = {
            ...presenceByJid,
            [from]: {
              unavailable: Boolean(env.payload?.unavailable),
              last_seen: (env.payload?.last_seen as string | null) ?? null,
            },
          };
        }
      }
    });
    return () => {
      unsub();
      for (const timer of typingTimers.values()) clearTimeout(timer);
      typingTimers.clear();
    };
  });
</script>

<div class="page-shell space-y-5">
  <header class="page-header">
    <div>
      <h1>Live Inbox &amp; Threads</h1>
      <p>
        Inspect persisted conversations, manage disappearing timers, and send replies or media.
      </p>
    </div>
    <button
      type="button"
      onclick={() => void loadChats()}
      disabled={!appStore.activeDeviceId}
      class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
    >
      <Icon name="refresh" class={`w-3.5 h-3.5 ${chatsLoading ? 'animate-spin' : ''}`} />
      Refresh Threads
    </button>
  </header>

  {#if !appStore.activeDeviceId}
    <div class="surface-card p-10 text-center space-y-2">
      <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">No Active Device Selected</h2>
      <p class="text-[13px] text-[var(--ink-secondary)]">
        Select or pair a device slot in the top strip to browse live threads and send replies.
      </p>
    </div>
  {:else}
    <!-- Golden Ratio Inbox (38.2% Thread List / 61.8% Timeline) -->
    <div class="surface-card overflow-hidden golden-split !items-stretch !gap-0 h-[calc(100dvh-14.5rem)] min-h-[420px] lg:h-[calc(100dvh-11.5rem)] lg:min-h-[500px]">
      <!-- Thread Master List (38.2%) -->
      <div
        class={`${mobileShowThread ? 'hidden lg:flex' : 'flex'} lg:border-r flex-col h-full min-h-0 min-w-0`}
        style="border-color: var(--border-hairline);"
      >
        <div class="p-3.5 border-b space-y-3 shrink-0" style="border-color: var(--border-hairline);">
          <div class="relative">
            <Icon name="search" class="w-4 h-4 text-[var(--ink-muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
            <input
              type="text"
              bind:value={search}
              onkeydown={(e) => e.key === 'Enter' && void loadChats()}
              placeholder="Search name or JID..."
              class="w-full pl-8 pr-3 py-1.5 text-xs field-control"
            />
          </div>

          <div class="flex items-center justify-between gap-2">
            <div
              class="inline-flex p-0.5 rounded-md border"
              style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
            >
              <button
                type="button"
                onclick={() => {
                  if (showArchived) {
                    showArchived = false;
                    void loadChats();
                  }
                }}
                class="px-2.5 py-1 rounded text-[11px] font-medium transition-colors hover:text-[var(--ink-primary)]"
                style={!showArchived
                  ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                  : 'color: var(--ink-secondary); border: 1px solid transparent;'}
              >
                Active
              </button>
              <button
                type="button"
                onclick={() => {
                  if (!showArchived) {
                    showArchived = true;
                    void loadChats();
                  }
                }}
                class="inline-flex items-center gap-1 px-2.5 py-1 rounded text-[11px] font-medium transition-colors hover:text-[var(--ink-primary)]"
                style={showArchived
                  ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                  : 'color: var(--ink-secondary); border: 1px solid transparent;'}
              >
                <Icon name="archive" class="w-3 h-3" />
                Archived
              </button>
            </div>

            <div class="flex items-center gap-1.5">
              <span class="text-[11px] text-[var(--ink-muted)] tabular-nums">
                {chats.length} {chats.length === 1 ? 'thread' : 'threads'}
              </span>
              <button
                type="button"
                onclick={() => void loadChats()}
                disabled={chatsLoading || !appStore.activeDeviceId}
                title="Refresh thread list"
                aria-label="Refresh thread list"
                class="p-1 rounded border hover:bg-[var(--bg-hover)] disabled:opacity-50"
                style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-secondary);"
              >
                <Icon name="refresh" class={`w-3.5 h-3.5 ${chatsLoading ? 'animate-spin' : ''}`} />
              </button>
            </div>
          </div>
        </div>

        <div class="flex-1 min-h-0 overflow-y-auto">
          {#if chats.length === 0}
            <div class="p-8 text-center text-xs text-[var(--ink-secondary)]">
              {chatsLoading ? 'Loading threads...' : 'No threads match the current filter.'}
            </div>
          {:else}
            {#each chats as chat (chat.jid)}
              {@const isSelected = selectedChat?.jid === chat.jid}
              <button
                type="button"
                onclick={() => {
                  selectedChat = chat;
                  mobileShowThread = true;
                }}
                class={`w-full px-4 py-3 text-left transition-colors flex items-start justify-between gap-2.5 border ${
                  isSelected
                    ? 'bg-[var(--pine-soft)]'
                    : 'bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] border-x-0 border-t-0 last:border-b-0'
                }`}
                style={isSelected
                  ? 'border-color: var(--pine-accent);'
                  : 'border-color: var(--border-hairline);'}
              >
                <div class="min-w-0 flex-1">
                  <div class="flex items-center gap-1.5">
                    <span class="text-[13px] font-semibold text-[var(--ink-primary)] truncate">
                      {chat.name || shortJid(chat.jid)}
                    </span>
                    {#if chat.pinned}
                      <Icon name="pin" class="w-3 h-3 text-[var(--pine-ink)] shrink-0" />
                    {/if}
                    {#if chat.ephemeral_expiration > 0}
                      <Icon name="clock" class="w-3 h-3 text-[var(--ink-secondary)] shrink-0" />
                    {/if}
                  </div>
                  <div
                    class="text-[11px] mono-data truncate mt-0.5"
                    style={`color: ${isSelected ? 'var(--ink-secondary)' : 'var(--ink-muted)'};`}
                  >
                    {chat.jid}
                  </div>
                </div>

                <div class="flex flex-col items-end gap-1.5 shrink-0">
                  <span
                    class="text-[11px] mono-data whitespace-nowrap"
                    style={`color: ${isSelected ? 'var(--ink-secondary)' : 'var(--ink-muted)'};`}
                  >
                    {formatTime(chat.last_message_time)}
                  </span>
                  {#if chat.unread_count > 0}
                    <span
                      class="px-1.5 py-0.5 rounded-full text-[10px] font-semibold text-white mono-data leading-none"
                      style="background-color: var(--pine-600);"
                    >
                      {chat.unread_count}
                    </span>
                  {/if}
                </div>
              </button>
            {/each}
          {/if}
        </div>
      </div>

      <!-- Detail Message Timeline (61.8%) -->
      <div
        class={`${mobileShowThread ? 'flex' : 'hidden lg:flex'} flex-col h-full min-h-0 min-w-0`}
        style="background-color: var(--bg-canvas);"
      >
        {#if !selectedChat}
          <div class="flex-1 flex flex-col items-center justify-center text-center p-8">
            <Icon name="chats" class="w-8 h-8 mb-2.5 text-[var(--ink-muted)]" />
            <p class="text-sm font-semibold text-[var(--ink-primary)]">Select a conversation thread</p>
            <p class="text-xs text-[var(--ink-secondary)] mt-1">
              Messages are stored in SQLite and updated live via <span class="mono-data">/ws</span>.
            </p>
          </div>
        {:else}
          {@const chat = selectedChat}
          <!-- Thread Header -->
          <div
            class="px-4 py-3 border-b space-y-2.5 shrink-0"
            style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
          >
            <div class="flex flex-wrap items-center justify-between gap-2.5">
              <div class="flex items-center gap-2 min-w-0">
                <button
                  type="button"
                  onclick={() => (mobileShowThread = false)}
                  class="lg:hidden min-w-[36px] min-h-[36px] inline-flex items-center justify-center rounded-md border text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors shrink-0"
                  style="border-color: var(--border-strong);"
                  aria-label="Back to thread list"
                >
                  <Icon name="chevron-left" class="w-4 h-4" />
                </button>
                <div class="min-w-0">
                  <div class="text-sm font-semibold text-[var(--ink-primary)] truncate">
                    {chat.name || shortJid(chat.jid)}
                  </div>
                  <div class="flex items-center gap-2 text-[11px] mono-data text-[var(--ink-secondary)] truncate">
                    <span class="truncate">{chat.jid}</span>
                    {#if chatPresenceByChat[chat.jid]}
                      <span style="color: var(--ok-text);">
                        &middot; {chatPresenceByChat[chat.jid].media === 'audio' ? 'recording audio...' : 'typing...'}
                      </span>
                    {:else if presenceByJid[chat.jid]}
                      <span style={presenceByJid[chat.jid].unavailable ? 'color: var(--ink-muted);' : 'color: var(--ok-text);'}>
                        &middot; {presenceByJid[chat.jid].unavailable
                          ? presenceByJid[chat.jid].last_seen
                            ? `last seen ${formatTime(presenceByJid[chat.jid].last_seen)}`
                            : 'offline'
                          : 'online'}
                      </span>
                    {/if}
                  </div>
                </div>
              </div>

              <div class="flex flex-wrap items-center gap-1.5">
                <label for="disappearing-select" class="sr-only">Disappearing message timer</label>
                <select
                  id="disappearing-select"
                  value={String(chat.ephemeral_expiration || 0)}
                  onchange={(e) =>
                    void handleDisappearingChange(chat, (e.currentTarget as HTMLSelectElement).value)}
                  class="pl-2.5 pr-7 py-1 text-xs field-control"
                  title="Disappearing messages timer"
                >
                  <option value="0">Timer: Off</option>
                  <option value="86400">Timer: 24h</option>
                  <option value="604800">Timer: 7d</option>
                  <option value="7776000">Timer: 90d</option>
                </select>

                <button
                  type="button"
                  onclick={() =>
                    void handleAction(
                      () => api.readChat(appStore.activeDeviceId!, chat.jid, chat.unread_count > 0),
                      chat.unread_count > 0 ? 'Marked as read' : 'Marked as unread',
                      false,
                    )}
                  class="px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  {chat.unread_count > 0 ? 'Mark Read' : 'Mark Unread'}
                </button>

                <button
                  type="button"
                  onclick={() =>
                    void handleAction(
                      () => api.pinChat(appStore.activeDeviceId!, chat.jid, !chat.pinned),
                      chat.pinned ? 'Thread unpinned' : 'Thread pinned',
                      false,
                    )}
                  class="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium rounded-md border transition-colors hover:bg-[var(--bg-hover)]"
                  style={chat.pinned
                    ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);'
                    : 'background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);'}
                >
                  <Icon name="pin" class="w-3.5 h-3.5" />
                  {chat.pinned ? 'Pinned' : 'Pin'}
                </button>

                <button
                  type="button"
                  onclick={() =>
                    void handleAction(
                      () => api.archiveChat(appStore.activeDeviceId!, chat.jid, !chat.archived),
                      chat.archived ? 'Thread unarchived' : 'Thread archived',
                      false,
                    )}
                  class="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  <Icon name="archive" class="w-3.5 h-3.5" />
                  {chat.archived ? 'Unarchive' : 'Archive'}
                </button>

                <button
                  type="button"
                  onclick={() =>
                    void handleAction(
                      () =>
                        api.requestChatHistory(
                          appStore.activeDeviceId!,
                          chat.jid,
                          messages[0]?.id,
                          messages[0]?.is_from_me ?? false,
                          50,
                        ),
                      'History backfill requested',
                    )}
                  class="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  <Icon name="refresh" class="w-3.5 h-3.5" />
                  Backfill
                </button>
              </div>
            </div>

            <!-- Thread Message Filter -->
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div class="relative flex-1 min-w-[180px]">
                <Icon name="search" class="w-3.5 h-3.5 text-[var(--ink-muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
                <input
                  type="text"
                  bind:value={msgSearch}
                  onkeydown={(e) => e.key === 'Enter' && void loadMessages()}
                  placeholder="Filter messages in this thread..."
                  class="w-full pl-8 pr-3 py-1 text-xs field-control"
                />
              </div>

              <button
                type="button"
                onclick={() => {
                  mediaOnly = !mediaOnly;
                  void loadMessages();
                }}
                class="px-2.5 py-1 rounded-md border text-xs font-medium transition-colors hover:bg-[var(--bg-hover)]"
                style={mediaOnly
                  ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);'
                  : 'background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-secondary);'}
              >
                Media Only
              </button>

              <button
                type="button"
                onclick={() => void loadMessages()}
                disabled={messagesLoading}
                title="Fetch latest messages"
                class="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium btn-secondary"
              >
                <Icon name="refresh" class={`w-3.5 h-3.5 ${messagesLoading ? 'animate-spin' : ''}`} />
                Refresh
              </button>
            </div>
          </div>

          <!-- Messages Scroll Area -->
          <div class="flex-1 min-h-0 overflow-y-auto p-4 space-y-3">
            {#if messagesLoading && messages.length === 0}
              <div class="text-center text-xs text-[var(--ink-secondary)] py-8">Loading messages...</div>
            {:else if messages.length === 0}
              <div class="text-center text-xs text-[var(--ink-secondary)] py-8">
                No messages match the current thread filter.
              </div>
            {:else}
              {#each messages as msg (msg.id)}
                {@const quote = contextQuoteText(msg.context)}
                <div class={`flex flex-col ${msg.is_from_me ? 'items-end' : 'items-start'}`}>
                  <div
                    class="group relative max-w-[85%] sm:max-w-[75%] rounded-lg px-3.5 py-2.5 border text-[13px]"
                    style={msg.is_revoked
                      ? 'background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-muted);'
                      : msg.is_from_me
                        ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--ink-primary);'
                        : 'background-color: var(--bg-surface); border-color: var(--border-hairline); color: var(--ink-primary);'}
                  >
                    <!-- Message Header + Accessible Action Trigger -->
                    <div class="flex items-center justify-between gap-3 mb-1">
                      <span
                        class="text-xs font-semibold truncate"
                        style={msg.is_from_me ? 'color: var(--pine-ink);' : 'color: var(--ink-primary);'}
                      >
                        {msg.is_from_me ? 'You' : msg.sender_name || shortJid(msg.sender)}
                      </span>

                      {#if !msg.is_revoked}
                        <div class="flex items-center gap-1 shrink-0">
                          <div class="hidden sm:flex items-center gap-0.5 opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 transition-opacity">
                            <button
                              type="button"
                              onclick={() => {
                                replyTarget = msg;
                                editTarget = null;
                              }}
                              title="Reply"
                              aria-label="Reply to message"
                              class="min-w-[36px] min-h-[36px] lg:min-w-0 lg:min-h-0 lg:p-1 inline-flex items-center justify-center rounded hover:bg-[var(--bg-hover)] text-[var(--ink-secondary)]"
                            >
                              <Icon name="reply" class="w-3.5 h-3.5" />
                            </button>
                            <button
                              type="button"
                              onclick={() =>
                                (reactTargetId = reactTargetId === msg.id ? null : msg.id)}
                              title="React"
                              aria-label="React to message"
                              class="min-w-[36px] min-h-[36px] lg:min-w-0 lg:min-h-0 lg:p-1 inline-flex items-center justify-center rounded hover:bg-[var(--bg-hover)] text-[var(--ink-secondary)]"
                            >
                              <Icon name="smile" class="w-3.5 h-3.5" />
                            </button>
                          </div>

                          <button
                            type="button"
                            onclick={() =>
                              (openActionMsgId = openActionMsgId === msg.id ? null : msg.id)}
                            title="Message actions"
                            aria-label="Open message actions"
                            aria-expanded={openActionMsgId === msg.id}
                            class="min-w-[36px] min-h-[36px] lg:min-w-0 lg:min-h-0 lg:p-1 inline-flex items-center justify-center rounded hover:bg-[var(--bg-hover)] text-[var(--ink-secondary)]"
                          >
                            <Icon name="more" class="w-3.5 h-3.5" />
                          </button>
                        </div>
                      {/if}
                    </div>

                    <!-- Quoted Reply Preview -->
                    {#if quote}
                      <div
                        class="mb-2 px-2.5 py-1.5 rounded-md border text-xs flex items-center gap-1.5"
                        style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
                      >
                        <Icon name="reply" class="w-3 h-3 shrink-0" />
                        <span class="truncate">{quote}</span>
                      </div>
                    {/if}

                    <!-- Media Attachment -->
                    {#if msg.media_type}
                      <div
                        class="mb-2 p-2.5 rounded-md border flex items-center justify-between gap-3"
                        style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
                      >
                        <div class="min-w-0">
                          <div class="text-[11px] font-semibold uppercase text-[var(--ink-secondary)]">
                            {msg.media_type}
                          </div>
                          <div class="truncate mono-data text-xs text-[var(--ink-primary)]">
                            {msg.filename || msg.mime_type || 'attachment'}
                            {#if msg.file_length}
                              <span class="text-[var(--ink-muted)]">({formatBytes(msg.file_length)})</span>
                            {/if}
                          </div>
                        </div>
                        <button
                          type="button"
                          onclick={() => void handleDownload(msg)}
                          disabled={downloadingId === msg.id}
                          class="px-2.5 py-1 text-xs font-medium btn-secondary shrink-0 inline-flex items-center gap-1"
                        >
                          <Icon name="download" class="w-3.5 h-3.5" />
                          {downloadingId === msg.id ? 'Loading...' : 'Download'}
                        </button>
                      </div>
                    {/if}

                    <!-- Message Body -->
                    <div class="whitespace-pre-wrap break-words leading-relaxed">
                      {msg.is_revoked
                        ? 'This message was revoked'
                        : msg.content || (msg.media_type ? '' : '[empty]')}
                    </div>

                    <!-- Metadata Footer -->
                    <div class="mt-1.5 flex items-center justify-end gap-1.5 text-[11px] text-[var(--ink-secondary)]">
                      {#if msg.edits && msg.edits.length > 0}
                        <span
                          class="px-1.5 py-0.5 rounded border text-[10px] leading-none"
                          style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
                        >
                          Edited
                        </span>
                      {/if}
                      {#if msg.is_starred}
                        <Icon name="star" class="w-3 h-3 text-[var(--warn-text)]" />
                      {/if}
                      {#if msg.is_pinned}
                        <Icon name="pin" class="w-3 h-3 text-[var(--pine-ink)]" />
                      {/if}
                      <span class="mono-data whitespace-nowrap">{formatTime(msg.timestamp)}</span>
                      {#if msg.is_from_me && !msg.is_revoked}
                        {@const ackState = ackMap[msg.id] ?? ''}
                        {#if ackState === 'read' || ackState === 'played'}
                          <span title={`Status: ${ackState}`}>
                            <Icon name="check-double" class="w-3.5 h-3.5 text-[var(--ok-text)]" />
                          </span>
                        {:else if ackState === 'delivered' || ackState === 'delivery'}
                          <span title={`Status: ${ackState}`}>
                            <Icon name="check-double" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
                          </span>
                        {:else if ackState === 'sent' || ackState === 'server'}
                          <span title={`Status: ${ackState}`}>
                            <Icon name="check" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
                          </span>
                        {:else}
                          <span title="Sent (pending delivery ack)">
                            <Icon name="check" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
                          </span>
                        {/if}
                      {/if}
                    </div>

                    <!-- Accessible Action Menu -->
                    {#if openActionMsgId === msg.id && !msg.is_revoked}
                      <div
                        class="mt-2 pt-2 border-t flex flex-wrap items-center gap-1"
                        style="border-color: var(--border-hairline);"
                      >
                        <button
                          type="button"
                          onclick={() => {
                            replyTarget = msg;
                            editTarget = null;
                            openActionMsgId = null;
                          }}
                          class="px-2 py-1 text-[11px] font-medium btn-secondary"
                        >
                          Reply
                        </button>
                        <button
                          type="button"
                          onclick={() => {
                            reactTargetId = reactTargetId === msg.id ? null : msg.id;
                          }}
                          class="px-2 py-1 text-[11px] font-medium btn-secondary"
                        >
                          React
                        </button>
                        {#if msg.is_from_me}
                          <button
                            type="button"
                            onclick={() => {
                              editTarget = msg;
                              replyTarget = null;
                              draftText = msg.content;
                              openActionMsgId = null;
                            }}
                            class="px-2 py-1 text-[11px] font-medium btn-secondary"
                          >
                            Edit
                          </button>
                        {/if}
                        <button
                          type="button"
                          onclick={() =>
                            void handleAction(
                              () =>
                                api.starMessage(
                                  appStore.activeDeviceId!,
                                  msg.id,
                                  msg.chat_jid,
                                  !msg.is_starred,
                                ),
                              msg.is_starred ? 'Unstarred' : 'Starred',
                            )}
                          class="px-2 py-1 text-[11px] font-medium btn-secondary"
                        >
                          {msg.is_starred ? 'Unstar' : 'Star'}
                        </button>
                        <button
                          type="button"
                          onclick={() =>
                            void handleAction(
                              () =>
                                api.pinMessage(
                                  appStore.activeDeviceId!,
                                  msg.id,
                                  msg.chat_jid,
                                  !msg.is_pinned,
                                ),
                              msg.is_pinned ? 'Unpinned' : 'Pinned',
                            )}
                          class="px-2 py-1 text-[11px] font-medium btn-secondary"
                        >
                          {msg.is_pinned ? 'Unpin' : 'Pin'}
                        </button>
                        <button
                          type="button"
                          onclick={() => {
                            forwardTarget = msg;
                            forwardForceReupload = false;
                            openActionMsgId = null;
                          }}
                          class="px-2 py-1 text-[11px] font-medium btn-secondary"
                        >
                          Forward
                        </button>
                        {#if !msg.is_from_me}
                          <button
                            type="button"
                            onclick={() =>
                              void handleAction(
                                () =>
                                  api.markMessageRead(
                                    appStore.activeDeviceId!,
                                    msg.id,
                                    msg.chat_jid,
                                  ),
                                'Message marked read',
                                false,
                              )}
                            class="px-2 py-1 text-[11px] font-medium btn-secondary"
                          >
                            Mark Read
                          </button>
                        {/if}
                        {#if msg.media_type}
                          <button
                            type="button"
                            onclick={() => {
                              openActionMsgId = null;
                              void handleDownload(msg);
                            }}
                            class="px-2 py-1 text-[11px] font-medium btn-secondary"
                          >
                            Download
                          </button>
                          {#if msg.media_type === 'audio' || msg.media_type === 'ptt'}
                            <button
                              type="button"
                              onclick={() =>
                                void handleAction(
                                  () =>
                                    api.markMessagePlayed(
                                      appStore.activeDeviceId!,
                                      msg.id,
                                      msg.chat_jid,
                                    ),
                                  'Marked as played',
                                  false,
                                )}
                              class="px-2 py-1 text-[11px] font-medium btn-secondary"
                            >
                              Mark Played
                            </button>
                          {/if}
                        {/if}
                        {#if msg.is_from_me}
                          <button
                            type="button"
                            onclick={() =>
                              void handleAction(
                                () =>
                                  api.revokeMessage(appStore.activeDeviceId!, msg.id, msg.chat_jid),
                                'Message revoked',
                              )}
                            class="px-2 py-1 text-[11px] font-medium btn-danger"
                          >
                            Revoke
                          </button>
                        {/if}
                        <button
                          type="button"
                          onclick={() =>
                            void handleAction(
                              () =>
                                api.deleteMessage(appStore.activeDeviceId!, msg.id, msg.chat_jid),
                              'Message deleted locally',
                            )}
                          class="px-2 py-1 text-[11px] font-medium btn-danger"
                        >
                          Delete
                        </button>
                      </div>
                    {/if}

                    <!-- Reaction Selector -->
                    {#if reactTargetId === msg.id}
                      <div
                        class="mt-2 pt-2 border-t flex flex-wrap items-center gap-1"
                        style="border-color: var(--border-hairline);"
                      >
                        {#each reactionChoices as choice (choice.label)}
                          <button
                            type="button"
                            onclick={() => void handleReact(msg, choice.value)}
                            class="px-2 py-1 rounded border text-[11px] font-medium hover:bg-[var(--bg-hover)] text-[var(--ink-primary)]"
                            style="background-color: var(--bg-surface); border-color: var(--border-strong);"
                          >
                            {choice.value} {choice.label}
                          </button>
                        {/each}
                      </div>
                    {/if}
                  </div>

                  {#if msg.reactions && msg.reactions.length > 0}
                    <div class="flex flex-wrap gap-1 mt-1 px-1">
                      {#each msg.reactions as r, rIdx (`${r.reactor_jid}-${r.emoji}-${rIdx}`)}
                        <span
                          class="px-1.5 py-0.5 rounded-full border text-xs text-[var(--ink-primary)]"
                          style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
                        >
                          {r.emoji}
                        </span>
                      {/each}
                    </div>
                  {/if}
                </div>
              {/each}
            {/if}
          </div>

          <!-- Inline Composer -->
          <form
            onsubmit={handleSend}
            class="p-3 sm:p-3.5 border-t space-y-2 shrink-0 min-w-0"
            style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
          >
            {#if replyTarget || editTarget}
              <div
                class="flex items-center justify-between px-3 py-1.5 rounded-md border text-xs"
                style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
              >
                <span class="truncate text-[var(--ink-primary)]">
                  {#if editTarget}
                    <strong>Editing:</strong> {editTarget.content}
                  {:else if replyTarget}
                    <strong>Replying to:</strong> {replyTarget.content || replyTarget.media_type}
                  {/if}
                </span>
                <button
                  type="button"
                  onclick={() => {
                    replyTarget = null;
                    editTarget = null;
                    draftText = '';
                  }}
                  class="text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] ml-2"
                  aria-label="Clear reply or edit target"
                >
                  <Icon name="x" class="w-3.5 h-3.5" />
                </button>
              </div>
            {/if}

            {#if mediaFile}
              <div
                class="flex items-center justify-between px-3 py-1.5 rounded-md border text-xs"
                style="background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--ink-primary);"
              >
                <span class="truncate">
                  <strong class="uppercase">{mediaKind}:</strong> {mediaFile.name} ({formatBytes(mediaFile.size)})
                </span>
                <button
                  type="button"
                  onclick={() => {
                    mediaFile = null;
                    if (fileInputEl) fileInputEl.value = '';
                  }}
                  class="ml-2 text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
                  aria-label="Remove attachment"
                >
                  <Icon name="x" class="w-3.5 h-3.5" />
                </button>
              </div>
            {/if}

            <div class="flex items-center gap-1.5 sm:gap-2 min-w-0">
              <select
                bind:value={mediaKind}
                class="pl-2 pr-7 py-2 text-xs field-control shrink-0"
                aria-label="Attachment type"
              >
                <option value="image">Image</option>
                <option value="video">Video</option>
                <option value="audio">Audio</option>
                <option value="file">File</option>
              </select>

              <input
                bind:this={fileInputEl}
                type="file"
                class="hidden"
                onchange={(e) => {
                  mediaFile = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
                }}
              />
              <button
                type="button"
                onclick={() => fileInputEl?.click()}
                class="min-w-[36px] min-h-[36px] inline-flex items-center justify-center p-2 btn-secondary shrink-0"
                title="Attach media file"
                aria-label="Attach media file"
              >
                <Icon name="paperclip" class="w-4 h-4" />
              </button>

              <textarea
                rows={Math.min(5, Math.max(1, draftText.split('\n').length))}
                bind:value={draftText}
                onkeydown={(e) => {
                  if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                    e.preventDefault();
                    if (!sending && (draftText.trim() || mediaFile)) {
                      (e.currentTarget as HTMLTextAreaElement).form?.requestSubmit();
                    }
                  }
                }}
                placeholder={mediaFile ? 'Optional caption...' : `Write a message to ${chat.name || shortJid(chat.jid)}...`}
                class="flex-1 min-w-0 min-h-[36px] max-h-36 px-2.5 sm:px-3 py-2 text-[13px] leading-snug field-control resize-y"
              ></textarea>

              <button
                type="submit"
                disabled={sending || (!draftText.trim() && !mediaFile)}
                class="px-3 sm:px-4 py-2 text-xs font-semibold inline-flex items-center gap-1.5 btn-primary shrink-0"
              >
                <Icon name="send" class="w-3.5 h-3.5" />
                {sending ? 'Sending...' : editTarget ? 'Save' : 'Send'}
              </button>
            </div>
          </form>
        {/if}
      </div>
    </div>
  {/if}
</div>

{#if forwardTarget}
  <div class="fixed inset-0 z-50 flex items-center justify-center p-4">
    <button
      type="button"
      onclick={() => (forwardTarget = null)}
      class="fixed inset-0 cursor-default"
      style="background-color: rgba(17, 20, 18, 0.55);"
      aria-label="Close forward modal"
    ></button>
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Forward Message"
      class="relative z-10 surface-card popover-shadow max-w-sm w-full p-5"
    >
      <form onsubmit={submitForward} class="space-y-3">
        <h3 class="text-sm font-semibold text-[var(--ink-primary)]">Forward Message</h3>
        <p class="text-xs text-[var(--ink-secondary)] truncate">
          {forwardTarget.content || forwardTarget.media_type}
        </p>
        <input
          type="text"
          bind:value={forwardPhone}
          placeholder="Target phone or JID (e.g. 14155550199)"
          required
          class="w-full px-3 py-2 text-xs mono-data field-control"
        />
        {#if forwardTarget.media_type}
          <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
            <input
              type="checkbox"
              bind:checked={forwardForceReupload}
              class="rounded accent-[var(--pine-accent)]"
            />
            Force re-upload media bytes
          </label>
        {/if}
        <div class="flex justify-end gap-2">
          <button
            type="button"
            onclick={() => (forwardTarget = null)}
            class="px-3 py-1.5 text-xs font-medium btn-secondary"
          >
            Cancel
          </button>
          <button type="submit" class="px-3 py-1.5 text-xs font-semibold btn-primary">
            Forward
          </button>
        </div>
      </form>
    </div>
  </div>
{/if}

{#if mediaPreview}
  <div class="fixed inset-0 z-50 flex items-center justify-center p-4">
    <button
      type="button"
      onclick={() => (mediaPreview = null)}
      class="fixed inset-0 cursor-default"
      style="background-color: rgba(17, 20, 18, 0.6);"
      aria-label="Close media preview"
    ></button>
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Media preview"
      class="relative z-10 surface-card popover-shadow max-w-2xl w-full overflow-hidden"
    >
      <div
        class="px-4 py-3 border-b flex items-center justify-between"
        style="border-color: var(--border-hairline);"
      >
        <span class="text-xs mono-data text-[var(--ink-primary)]">
          {mediaPreview.filename || mediaPreview.message_id} ({formatBytes(mediaPreview.file_length)})
        </span>
        <button
          type="button"
          onclick={() => (mediaPreview = null)}
          class="p-1 text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
          aria-label="Close preview"
        >
          <Icon name="x" class="w-4 h-4" />
        </button>
      </div>
      <div
        class="p-4 flex items-center justify-center max-h-[70vh]"
        style="background-color: var(--bg-inset);"
      >
        <img
          src={`data:${mediaPreview.mime_type};base64,${mediaPreview.data_base64}`}
          alt={mediaPreview.filename}
          class="max-h-[65vh] object-contain rounded"
        />
      </div>
      <div
        class="px-4 py-2 text-[11px] text-[var(--ink-secondary)] flex justify-between border-t"
        style="border-color: var(--border-hairline);"
      >
        <span class="mono-data">{mediaPreview.mime_type}</span>
        <span>{formatTime(new Date().toISOString())}</span>
      </div>
    </div>
  </div>
{/if}
