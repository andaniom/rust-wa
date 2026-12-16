<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { api, ApiError } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import { generateIdempotencyKey, normalizeLocalDateTime } from '../lib/format';
  import type { InteractiveButton, InteractiveCard, PhoneCheckResult } from '../lib/types';

  type SendTab =
    | 'text'
    | 'image'
    | 'video'
    | 'audio'
    | 'file'
    | 'sticker'
    | 'contact'
    | 'link'
    | 'location'
    | 'poll'
    | 'interactive'
    | 'presence';

  const tabs: Array<{ id: SendTab; label: string; endpoint: string }> = [
    { id: 'text', label: 'Text', endpoint: 'POST /send/message' },
    { id: 'image', label: 'Image', endpoint: 'POST /send/image' },
    { id: 'video', label: 'Video', endpoint: 'POST /send/video' },
    { id: 'audio', label: 'Audio', endpoint: 'POST /send/audio' },
    { id: 'file', label: 'File', endpoint: 'POST /send/file' },
    { id: 'sticker', label: 'Sticker', endpoint: 'POST /send/sticker' },
    { id: 'contact', label: 'Contact', endpoint: 'POST /send/contact' },
    { id: 'link', label: 'Link', endpoint: 'POST /send/link' },
    { id: 'location', label: 'Location', endpoint: 'POST /send/location' },
    { id: 'poll', label: 'Poll', endpoint: 'POST /send/poll' },
    { id: 'interactive', label: 'Interactive', endpoint: 'POST /send/interactive' },
    { id: 'presence', label: 'Presence', endpoint: 'POST /send/presence' },
  ];

  const weekdayOptions: Array<{ value: number; label: string }> = [
    { value: 1, label: 'Mon' },
    { value: 2, label: 'Tue' },
    { value: 3, label: 'Wed' },
    { value: 4, label: 'Thu' },
    { value: 5, label: 'Fri' },
    { value: 6, label: 'Sat' },
    { value: 0, label: 'Sun' },
  ];

  let activeTab = $state<SendTab>('text');
  let phone = $state('');
  let idempotencyKey = $state('');
  let submitting = $state(false);
  let lastResult = $state<unknown>(null);
  let lastStatus = $state<number | null>(null);
  let lastError = $state('');

  // Progressive disclosure toggles
  let showOptionalFields = $state(false);

  // Phone verification check
  let checkingPhone = $state(false);
  let phoneCheckResult = $state<PhoneCheckResult | null>(null);

  // Text & Shared flags
  let message = $state('');
  let mentionsText = $state('');
  let replyMessageId = $state('');
  let isForwarded = $state(false);
  let viewOnce = $state(false);
  let durationSecs = $state('');

  // Media
  let mediaSource = $state<'file' | 'url' | 'base64'>('file');
  let mediaFile = $state<File | null>(null);
  let mediaUrl = $state('');
  let mediaBase64 = $state('');
  let mediaFilename = $state('');
  let mediaMimeType = $state('');
  let mediaCaption = $state('');
  let mediaDurationSecs = $state('');
  let compressMedia = $state(true);
  let isVoiceNote = $state(false);

  // Contact
  let contactName = $state('');
  let contactPhone = $state('');

  // Link
  let linkUrl = $state('');
  let linkCaption = $state('');

  // Location
  let latitude = $state('37.7749');
  let longitude = $state('-122.4194');
  let locationName = $state('');
  let locationAddress = $state('');

  // Poll
  let pollQuestion = $state('');
  let pollOptionsText = $state('Yes\nNo\nMaybe');
  let pollMaxAnswer = $state(1);

  // Interactive
  let interactiveBody = $state('');
  let interactiveFooter = $state('');
  let interactiveButtons = $state<InteractiveButton[]>([
    { id: 'ack_sla', title: 'Acknowledge SLA' },
    { id: 'escalate_ops', title: 'Escalate to Ops' },
  ]);
  let interactiveCards = $state<InteractiveCard[]>([]);

  // Presence
  let presenceType = $state<'available' | 'unavailable'>('available');
  let chatPresenceAction = $state<'start' | 'stop'>('start');

  // Schedule & Recurrence
  let enableSchedule = $state(false);
  let scheduledAtLocal = $state('');
  let timezone = $state(
    typeof Intl !== 'undefined' ? Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC' : 'UTC',
  );
  let recurrence = $state<'once' | 'daily' | 'weekly' | 'monthly'>('once');
  let weekdays = $state<number[]>([1, 3, 5]);
  let dayOfMonth = $state('1');
  let endAtLocal = $state('');
  let occurrenceLimit = $state('');

  let currentEndpoint = $derived(
    tabs.find((t) => t.id === activeTab)?.endpoint ?? 'POST /send/message',
  );

  function isMediaTab(tab: SendTab): tab is 'image' | 'video' | 'audio' | 'file' | 'sticker' {
    return ['image', 'video', 'audio', 'file', 'sticker'].includes(tab);
  }

  let scheduleSummaryText = $derived.by(() => {
    if (!enableSchedule) return 'Immediate dispatch';
    const tz = timezone.trim() || 'UTC';
    const when = scheduledAtLocal ? scheduledAtLocal.replace('T', ' ') : 'pick start time';
    let rule = '';
    if (recurrence === 'once') {
      rule = `Once at ${when}`;
    } else if (recurrence === 'daily') {
      rule = `Daily starting ${when}`;
    } else if (recurrence === 'weekly') {
      const names = weekdayOptions
        .filter((w) => weekdays.includes(w.value))
        .map((w) => w.label)
        .join(', ');
      rule = `Weekly (${names || 'no days'}) from ${when}`;
    } else {
      rule = `Monthly on day ${dayOfMonth || '1'} from ${when}`;
    }
    const caps: string[] = [];
    if (endAtLocal.trim()) caps.push(`until ${endAtLocal.replace('T', ' ')}`);
    if (occurrenceLimit.trim()) caps.push(`max ${occurrenceLimit} runs`);
    return `${rule} · ${tz}${caps.length ? ` (${caps.join(', ')})` : ''}`;
  });

  let payloadPreview = $derived.by(() => {
    const sched = buildScheduleJsonFields();
    const parsedDuration =
      durationSecs.trim() && Number(durationSecs) > 0 ? Number(durationSecs) : undefined;
    const parsedMediaDuration =
      mediaDurationSecs.trim() && Number(mediaDurationSecs) > 0
        ? Number(mediaDurationSecs)
        : undefined;

    if (activeTab === 'presence') {
      return { type: presenceType };
    }

    const base: Record<string, unknown> = {
      phone: phone.trim() || '<phone_or_jid>',
    };

    if (activeTab === 'text') {
      const mentions = mentionsText
        .split(',')
        .map((s) => s.trim())
        .filter(Boolean);
      base.message = message || '<message>';
      if (replyMessageId.trim()) base.reply_message_id = replyMessageId.trim();
      if (mentions.length > 0) base.mentions = mentions;
      if (isForwarded) base.is_forwarded = true;
      if (parsedDuration !== undefined) base.duration = parsedDuration;
    } else if (isMediaTab(activeTab)) {
      if (mediaSource === 'file') {
        base[activeTab] = mediaFile ? `<File: ${mediaFile.name}>` : '<multipart_file>';
      } else if (mediaSource === 'url') {
        base[`${activeTab}_url`] = mediaUrl.trim() || '<media_url>';
      } else {
        base.content_base64 = mediaBase64.trim()
          ? `<base64: ${mediaBase64.trim().length} chars>`
          : '<base64>';
      }
      if (mediaCaption.trim() && activeTab !== 'sticker' && activeTab !== 'audio') {
        base.caption = mediaCaption.trim();
      }
      if (mediaFilename.trim()) base.filename = mediaFilename.trim();
      if (mediaMimeType.trim()) base.mime_type = mediaMimeType.trim();
      base.compress = compressMedia;
      if (viewOnce) base.view_once = true;
      if (isForwarded) base.is_forwarded = true;
      if (replyMessageId.trim()) base.reply_message_id = replyMessageId.trim();
      if (parsedDuration !== undefined) base.duration = parsedDuration;
      if ((activeTab === 'audio' || activeTab === 'video') && parsedMediaDuration !== undefined) {
        base.media_duration = parsedMediaDuration;
      }
      if (activeTab === 'audio' && isVoiceNote) base.ptt = true;
    } else if (activeTab === 'contact') {
      base.contact_name = contactName.trim() || '<contact_name>';
      base.contact_phone = contactPhone.trim() || '<contact_phone>';
    } else if (activeTab === 'link') {
      base.link = linkUrl.trim() || '<url>';
      if (linkCaption.trim()) base.caption = linkCaption.trim();
    } else if (activeTab === 'location') {
      base.latitude = Number(latitude);
      base.longitude = Number(longitude);
      if (locationName.trim()) base.name = locationName.trim();
      if (locationAddress.trim()) base.address = locationAddress.trim();
    } else if (activeTab === 'poll') {
      base.question = pollQuestion.trim() || '<question>';
      base.options = pollOptionsText
        .split('\n')
        .map((s) => s.trim())
        .filter(Boolean);
      base.max_answer = pollMaxAnswer;
    } else if (activeTab === 'interactive') {
      base.body = interactiveBody || '<body>';
      if (interactiveFooter.trim()) base.footer = interactiveFooter.trim();
      const validButtons = interactiveButtons.filter((b) => b.id.trim() && b.title.trim());
      if (validButtons.length > 0) base.buttons = validButtons;
      const validCards = interactiveCards.filter((c) => c.title.trim());
      if (validCards.length > 0) base.cards = validCards;
    }

    return { ...base, ...sched };
  });

  function toggleWeekday(day: number) {
    if (weekdays.includes(day)) {
      weekdays = weekdays.filter((d) => d !== day);
    } else {
      weekdays = [...weekdays, day];
    }
  }

  function addCard() {
    interactiveCards = [
      ...interactiveCards,
      {
        title: '',
        body: '',
        footer: '',
        image_url: '',
        buttons: [{ id: `card_${interactiveCards.length + 1}_btn`, title: 'Open' }],
      },
    ];
  }

  function addCardButton(cardIdx: number) {
    interactiveCards = interactiveCards.map((c, idx) =>
      idx === cardIdx
        ? { ...c, buttons: [...c.buttons, { id: `btn_${c.buttons.length + 1}`, title: '' }] }
        : c,
    );
  }

  function removeCardButton(cardIdx: number, btnIdx: number) {
    interactiveCards = interactiveCards.map((c, idx) =>
      idx === cardIdx ? { ...c, buttons: c.buttons.filter((_, b) => b !== btnIdx) } : c,
    );
  }

  async function handleCheckPhone() {
    const devId = appStore.activeDeviceId;
    if (!devId || !phone.trim()) return;
    checkingPhone = true;
    phoneCheckResult = null;
    try {
      const res = await api.checkPhones(devId, [phone.trim()]);
      phoneCheckResult = res[0] ?? null;
    } catch (err) {
      appStore.notifyError('Phone check failed', err instanceof Error ? err.message : String(err));
    } finally {
      checkingPhone = false;
    }
  }

  function buildScheduleJsonFields(): Record<string, unknown> {
    if (!enableSchedule || !scheduledAtLocal) return {};
    const schedNaive = normalizeLocalDateTime(scheduledAtLocal);
    const out: Record<string, unknown> = {
      scheduled_at: schedNaive,
      timezone: timezone.trim() || 'UTC',
      recurrence,
    };
    if (recurrence === 'weekly' && weekdays.length > 0) {
      out.weekdays = weekdays;
    }
    if (recurrence === 'monthly' && dayOfMonth.trim()) {
      out.day_of_month = Number(dayOfMonth);
    }
    if (endAtLocal.trim()) {
      out.end_at = normalizeLocalDateTime(endAtLocal);
    }
    if (occurrenceLimit.trim()) {
      out.occurrence_limit = Number(occurrenceLimit);
    }
    return out;
  }

  async function handleSubmit(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId) {
      appStore.notifyError('Select a device slot first');
      return;
    }

    submitting = true;
    lastError = '';
    lastResult = null;
    lastStatus = null;
    const idem = idempotencyKey.trim() || undefined;
    const sched = buildScheduleJsonFields();

    const parsedDuration =
      durationSecs.trim() && Number(durationSecs) > 0 ? Number(durationSecs) : undefined;
    const parsedMediaDuration =
      mediaDurationSecs.trim() && Number(mediaDurationSecs) > 0
        ? Number(mediaDurationSecs)
        : undefined;

    try {
      let res: unknown;
      if (activeTab === 'text') {
        const mentions = mentionsText
          .split(',')
          .map((s) => s.trim())
          .filter(Boolean);
        res = await api.sendText(
          devId,
          {
            phone: phone.trim(),
            message,
            reply_message_id: replyMessageId.trim() || undefined,
            mentions: mentions.length > 0 ? mentions : undefined,
            is_forwarded: isForwarded || undefined,
            duration: parsedDuration,
            ...(sched as Record<string, never>),
          },
          idem,
        );
      } else if (isMediaTab(activeTab)) {
        if (mediaSource === 'file') {
          if (!mediaFile) throw new Error('Please choose a file to upload');
          const fd = new FormData();
          fd.set('phone', phone.trim());
          fd.set(activeTab, mediaFile);
          fd.set('compress', String(compressMedia));
          fd.set('view_once', String(viewOnce));
          fd.set('is_forwarded', String(isForwarded));
          if (replyMessageId.trim()) fd.set('reply_message_id', replyMessageId.trim());
          if (mediaCaption.trim()) fd.set('caption', mediaCaption.trim());
          if (mediaFilename.trim()) fd.set('filename', mediaFilename.trim());
          if (mediaMimeType.trim()) fd.set('mime_type', mediaMimeType.trim());
          if (parsedDuration !== undefined) fd.set('duration', String(parsedDuration));
          if (
            (activeTab === 'audio' || activeTab === 'video') &&
            parsedMediaDuration !== undefined
          ) {
            fd.set('media_duration', String(parsedMediaDuration));
          }
          if (activeTab === 'audio') fd.set('ptt', String(isVoiceNote));
          for (const [k, v] of Object.entries(sched)) {
            if (k === 'weekdays') {
              fd.set('weekdays', JSON.stringify(v));
            } else {
              fd.set(k, String(v));
            }
          }
          res = await api.sendMediaMultipart(devId, activeTab, fd, idem);
        } else {
          const urlKey = `${activeTab}_url`;
          if (mediaSource === 'url' && !mediaUrl.trim()) {
            throw new Error('Please enter a media URL');
          }
          if (mediaSource === 'base64' && !mediaBase64.trim()) {
            throw new Error('Please enter a base64 media payload');
          }
          res = await api.sendMediaJson(
            devId,
            activeTab,
            {
              phone: phone.trim(),
              ...(mediaSource === 'url'
                ? { [urlKey]: mediaUrl.trim() }
                : { content_base64: mediaBase64.trim() }),
              caption: mediaCaption.trim() || undefined,
              filename: mediaFilename.trim() || undefined,
              mime_type: mediaMimeType.trim() || undefined,
              compress: compressMedia,
              view_once: viewOnce,
              is_forwarded: isForwarded,
              duration: parsedDuration,
              ...((activeTab === 'audio' || activeTab === 'video') &&
              parsedMediaDuration !== undefined
                ? { media_duration: parsedMediaDuration }
                : {}),
              reply_message_id: replyMessageId.trim() || undefined,
              ...(activeTab === 'audio' ? { ptt: isVoiceNote } : {}),
              ...sched,
            },
            idem,
          );
        }
      } else if (activeTab === 'contact') {
        res = await api.sendContact(
          devId,
          {
            phone: phone.trim(),
            contact_name: contactName.trim(),
            contact_phone: contactPhone.trim(),
            ...sched,
          },
          idem,
        );
      } else if (activeTab === 'link') {
        res = await api.sendLink(
          devId,
          {
            phone: phone.trim(),
            link: linkUrl.trim(),
            caption: linkCaption.trim() || undefined,
            ...sched,
          },
          idem,
        );
      } else if (activeTab === 'location') {
        res = await api.sendLocation(
          devId,
          {
            phone: phone.trim(),
            latitude: Number(latitude),
            longitude: Number(longitude),
            name: locationName.trim() || undefined,
            address: locationAddress.trim() || undefined,
            ...sched,
          },
          idem,
        );
      } else if (activeTab === 'poll') {
        const options = pollOptionsText
          .split('\n')
          .map((s) => s.trim())
          .filter(Boolean);
        if (options.length < 2) throw new Error('Provide at least 2 poll options');
        res = await api.sendPoll(
          devId,
          {
            phone: phone.trim(),
            question: pollQuestion.trim(),
            options,
            max_answer: pollMaxAnswer,
            ...sched,
          },
          idem,
        );
      } else if (activeTab === 'interactive') {
        const validButtons = interactiveButtons.filter((b) => b.id.trim() && b.title.trim());
        const validCards: InteractiveCard[] = interactiveCards
          .filter((c) => c.title.trim())
          .map((c) => ({
            title: c.title.trim(),
            ...(c.body?.trim() ? { body: c.body.trim() } : {}),
            ...(c.footer?.trim() ? { footer: c.footer.trim() } : {}),
            ...(c.image_url?.trim() ? { image_url: c.image_url.trim() } : {}),
            buttons: c.buttons.filter((b) => b.id.trim() && b.title.trim()),
          }));
        res = await api.sendInteractive(
          devId,
          {
            phone: phone.trim(),
            body: interactiveBody,
            footer: interactiveFooter.trim() || undefined,
            buttons: validButtons.length > 0 ? validButtons : undefined,
            cards: validCards.length > 0 ? validCards : undefined,
            ...sched,
          },
          idem,
        );
      } else if (activeTab === 'presence') {
        res = await api.sendPresence(devId, presenceType);
      }

      lastResult = res;
      lastStatus = 200;
      appStore.notifySuccess(enableSchedule ? 'Scheduled dispatch queued' : 'Dispatched successfully');
    } catch (err) {
      lastStatus = err instanceof ApiError ? err.status : 400;
      lastError = err instanceof Error ? err.message : String(err);
      appStore.notifyError('Dispatch failed', lastError);
    } finally {
      submitting = false;
    }
  }

  async function triggerChatPresence() {
    const devId = appStore.activeDeviceId;
    if (!devId || !phone.trim()) return;
    try {
      const res = await api.sendChatPresence(devId, phone.trim(), chatPresenceAction);
      lastResult = res;
      lastStatus = 200;
      appStore.notifySuccess(`Chat typing indicator: ${chatPresenceAction}`);
    } catch (err) {
      lastStatus = err instanceof ApiError ? err.status : 400;
      lastError = err instanceof Error ? err.message : String(err);
      appStore.notifyError('Chat presence failed', lastError);
    }
  }
</script>

<div class="page-shell space-y-5">
  <!-- Clean Header -->
  <header class="page-header">
    <div>
      <h1>Dispatch Studio</h1>
      <p>
        Compose structured payloads, configure recurrence schedules, and inspect live API responses.
      </p>
    </div>

    <span
      class="px-2.5 py-1 rounded-md border text-xs mono-data text-[var(--ink-primary)]"
      style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
    >
      {currentEndpoint}
    </span>
  </header>

  <!-- Segmented Message-Type Selector -->
  <nav
    aria-label="Message payload types"
    class="surface-inset p-1.5 flex flex-wrap items-center gap-1"
  >
    {#each tabs as tab (tab.id)}
      {@const active = activeTab === tab.id}
      <button
        type="button"
        onclick={() => (activeTab = tab.id)}
        class={`px-2.5 py-1.5 rounded-md text-xs font-medium transition-colors ${
          active ? '' : 'hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'
        }`}
        style={active
          ? 'background-color: var(--pine-600); color: #FFFFFF; font-weight: 600;'
          : 'color: var(--ink-secondary); border: 1px solid transparent;'}
      >
        {tab.label}
      </button>
    {/each}
  </nav>

  <!-- Golden Ratio 61.8% / 38.2% Split -->
  <div class="golden-split-reverse items-start">
    <!-- Left (61.8%): Focused Composer Form -->
    <form onsubmit={handleSubmit} class="surface-card p-5 space-y-4">
      {#if activeTab !== 'presence'}
        <div>
          <label for="send-phone" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
            Recipient Phone / JID
          </label>
          <div class="flex flex-wrap gap-2">
            <input
              id="send-phone"
              type="text"
              bind:value={phone}
              required
              placeholder="14155550199@s.whatsapp.net or 120363...@g.us"
              class="flex-1 min-w-[200px] px-3 py-2 text-[13px] mono-data field-control"
            />
            <button
              type="button"
              onclick={() => void handleCheckPhone()}
              disabled={checkingPhone || !phone.trim() || !appStore.activeDeviceId}
              class="inline-flex items-center gap-1.5 px-3 py-2 text-xs font-medium btn-secondary"
            >
              <Icon name="check" class="w-3.5 h-3.5 text-[var(--pine-ink)]" />
              {checkingPhone ? 'Checking...' : 'Check WhatsApp'}
            </button>
          </div>
          {#if phoneCheckResult}
            <div class="mt-1.5 text-xs flex items-center gap-2">
              <span
                class="px-2 py-0.5 rounded-full border font-medium"
                style={phoneCheckResult.is_on_whatsapp
                  ? 'background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);'
                  : 'background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);'}
              >
                {phoneCheckResult.is_on_whatsapp ? 'Registered on WhatsApp' : 'Not registered'}
              </span>
              {#if phoneCheckResult.jid}
                <span class="mono-data text-[var(--ink-secondary)]">{phoneCheckResult.jid}</span>
              {/if}
            </div>
          {/if}
        </div>
      {/if}

      <!-- Tab-Specific Primary Fields -->
      {#if activeTab === 'text'}
        <div>
          <label for="send-text-body" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
            Message Body
          </label>
          <textarea
            id="send-text-body"
            rows="4"
            bind:value={message}
            required
            placeholder="Write your WhatsApp message..."
            class="w-full px-3 py-2 text-[13px] field-control"
          ></textarea>
        </div>
      {:else if isMediaTab(activeTab)}
        <div class="space-y-3">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <span class="text-xs font-medium text-[var(--ink-primary)]">Media Source</span>
            <div
              class="inline-flex gap-1 p-1 rounded-md border"
              style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
            >
              {#each ['file', 'url', 'base64'] as src (src)}
                <button
                  type="button"
                  onclick={() => (mediaSource = src as typeof mediaSource)}
                  class="px-2.5 py-1 rounded text-xs font-medium capitalize transition-colors hover:text-[var(--ink-primary)]"
                  style={mediaSource === src
                    ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                    : 'color: var(--ink-secondary); border: 1px solid transparent;'}
                >
                  {src === 'url' ? 'URL' : src === 'base64' ? 'Base64' : 'File'}
                </button>
              {/each}
            </div>
          </div>

          {#if mediaSource === 'file'}
            <div>
              <label for="send-media-file" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                Upload {activeTab} payload (multipart/form-data)
              </label>
              <input
                id="send-media-file"
                type="file"
                onchange={(e) => {
                  mediaFile = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
                }}
                class="block w-full text-xs text-[var(--ink-secondary)] file:mr-3 file:py-1.5 file:px-3 file:rounded-md file:border file:border-[var(--border-strong)] file:bg-[var(--bg-inset)] file:text-xs file:font-medium hover:file:bg-[var(--bg-hover)]"
              />
            </div>
          {:else if mediaSource === 'url'}
            <div>
              <label for="send-media-url" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                Remote {activeTab} URL (application/json)
              </label>
              <input
                id="send-media-url"
                type="url"
                bind:value={mediaUrl}
                placeholder={`https://example.com/sample.${activeTab === 'image' ? 'png' : 'bin'}`}
                class="w-full px-3 py-2 text-[13px] mono-data field-control"
              />
            </div>
          {:else}
            <div>
              <label for="send-media-b64" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                Base64 {activeTab} Payload (application/json)
              </label>
              <textarea
                id="send-media-b64"
                rows="3"
                bind:value={mediaBase64}
                placeholder="Base64 content or data:...;base64,..."
                class="w-full px-3 py-2 text-xs mono-data field-control"
              ></textarea>
            </div>
          {/if}

          {#if activeTab !== 'sticker' && activeTab !== 'audio'}
            <div>
              <label for="media-caption" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                Caption <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
              </label>
              <input
                id="media-caption"
                type="text"
                bind:value={mediaCaption}
                class="w-full px-3 py-2 text-[13px] field-control"
              />
            </div>
          {/if}
        </div>
      {:else if activeTab === 'contact'}
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div>
            <label for="c-name" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              Contact Name
            </label>
            <input id="c-name" type="text" bind:value={contactName} required class="w-full px-3 py-2 text-[13px] field-control" />
          </div>
          <div>
            <label for="c-phone" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              Contact Phone
            </label>
            <input id="c-phone" type="text" bind:value={contactPhone} required class="w-full px-3 py-2 text-[13px] mono-data field-control" />
          </div>
        </div>
      {:else if activeTab === 'link'}
        <div class="space-y-3">
          <div>
            <label for="l-url" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">URL</label>
            <input id="l-url" type="url" bind:value={linkUrl} required placeholder="https://example.com" class="w-full px-3 py-2 text-[13px] mono-data field-control" />
          </div>
          <div>
            <label for="l-cap" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Caption</label>
            <input id="l-cap" type="text" bind:value={linkCaption} class="w-full px-3 py-2 text-[13px] field-control" />
          </div>
        </div>
      {:else if activeTab === 'location'}
        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div>
            <label for="loc-lat" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Latitude</label>
            <input id="loc-lat" type="number" step="any" bind:value={latitude} required class="w-full px-3 py-2 text-[13px] mono-data field-control" />
          </div>
          <div>
            <label for="loc-lng" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Longitude</label>
            <input id="loc-lng" type="number" step="any" bind:value={longitude} required class="w-full px-3 py-2 text-[13px] mono-data field-control" />
          </div>
          <div>
            <label for="loc-name" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Place Name</label>
            <input id="loc-name" type="text" bind:value={locationName} class="w-full px-3 py-2 text-[13px] field-control" />
          </div>
          <div>
            <label for="loc-addr" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Address</label>
            <input id="loc-addr" type="text" bind:value={locationAddress} class="w-full px-3 py-2 text-[13px] field-control" />
          </div>
        </div>
      {:else if activeTab === 'poll'}
        <div class="space-y-3">
          <div>
            <label for="poll-q" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Poll Question</label>
            <input id="poll-q" type="text" bind:value={pollQuestion} required placeholder="Preferred release window?" class="w-full px-3 py-2 text-[13px] field-control" />
          </div>
          <div>
            <label for="poll-opts" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Options (one per line)</label>
            <textarea id="poll-opts" rows="4" bind:value={pollOptionsText} class="w-full px-3 py-2 text-[13px] field-control"></textarea>
          </div>
          <div class="w-40">
            <label for="poll-max" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Max Answers</label>
            <input id="poll-max" type="number" min="1" max="12" bind:value={pollMaxAnswer} class="w-full px-3 py-2 text-[13px] mono-data field-control" />
          </div>
        </div>
      {:else if activeTab === 'interactive'}
        <div class="space-y-4">
          <div>
            <label for="int-body" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Message Body</label>
            <textarea id="int-body" rows="3" bind:value={interactiveBody} required placeholder="Weekly fulfillment & SLA digest is ready for review." class="w-full px-3 py-2 text-[13px] field-control"></textarea>
          </div>

          <div>
            <label for="int-footer" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              Footer <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
            </label>
            <input id="int-footer" type="text" bind:value={interactiveFooter} placeholder="rust-wa automated dispatch" class="w-full px-3 py-2 text-[13px] field-control" />
          </div>

          <!-- Interactive Buttons -->
          <div class="space-y-2">
            <div class="flex items-center justify-between">
              <span class="text-xs font-semibold text-[var(--ink-primary)]">Interactive Buttons</span>
              <button
                type="button"
                onclick={() =>
                  (interactiveButtons = [
                    ...interactiveButtons,
                    { id: `btn_${interactiveButtons.length + 1}`, title: '' },
                  ])}
                class="text-xs font-semibold inline-flex items-center gap-1 hover:underline"
                style="color: var(--pine-ink);"
              >
                <Icon name="plus" class="w-3.5 h-3.5" />
                Add Button
              </button>
            </div>
            {#each interactiveButtons as btn, idx (idx)}
              <div class="flex gap-2 items-center">
                <input
                  type="text"
                  bind:value={btn.id}
                  placeholder="button_id"
                  class="w-36 px-2.5 py-1.5 text-xs mono-data field-control"
                />
                <input
                  type="text"
                  bind:value={btn.title}
                  placeholder="Button label"
                  class="flex-1 px-2.5 py-1.5 text-xs field-control"
                />
                <button
                  type="button"
                  onclick={() => (interactiveButtons = interactiveButtons.filter((_, i) => i !== idx))}
                  class="p-1.5 text-[var(--ink-muted)] hover:text-[var(--danger-text)]"
                  aria-label="Remove button"
                >
                  <Icon name="trash" class="w-3.5 h-3.5" />
                </button>
              </div>
            {/each}
          </div>

          <!-- Carousel Cards -->
          <div class="space-y-2 pt-2 border-t" style="border-color: var(--border-hairline);">
            <div class="flex items-center justify-between">
              <span class="text-xs font-semibold text-[var(--ink-primary)]">Carousel Cards</span>
              <button
                type="button"
                onclick={addCard}
                class="text-xs font-semibold inline-flex items-center gap-1 hover:underline"
                style="color: var(--pine-ink);"
              >
                <Icon name="card" class="w-3.5 h-3.5" />
                Add Card
              </button>
            </div>

            {#if interactiveCards.length > 0}
              <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                {#each interactiveCards as card, cIdx (cIdx)}
                  <div class="surface-inset p-3 space-y-2">
                    <div class="flex items-center justify-between">
                      <span class="text-xs font-semibold text-[var(--ink-primary)]">
                        Card #{cIdx + 1}
                      </span>
                      <button
                        type="button"
                        onclick={() =>
                          (interactiveCards = interactiveCards.filter((_, i) => i !== cIdx))}
                        class="p-1 text-[var(--ink-muted)] hover:text-[var(--danger-text)]"
                        aria-label="Remove card"
                      >
                        <Icon name="x" class="w-3.5 h-3.5" />
                      </button>
                    </div>
                    <input
                      type="text"
                      bind:value={card.title}
                      placeholder="Card title (required)"
                      class="w-full px-2.5 py-1.5 text-xs field-control"
                    />
                    <input
                      type="url"
                      bind:value={card.image_url}
                      placeholder="Card image URL (optional)"
                      class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                    />
                    <textarea
                      rows="2"
                      bind:value={card.body}
                      placeholder="Card body (optional)"
                      class="w-full px-2.5 py-1.5 text-xs field-control"
                    ></textarea>
                    <input
                      type="text"
                      bind:value={card.footer}
                      placeholder="Card footer (optional)"
                      class="w-full px-2.5 py-1.5 text-xs field-control"
                    />
                    <div class="space-y-1.5 pt-1">
                      <div class="flex items-center justify-between">
                        <span class="text-[11px] font-medium text-[var(--ink-secondary)]">Card Buttons</span>
                        <button
                          type="button"
                          onclick={() => addCardButton(cIdx)}
                          class="text-[11px] font-semibold hover:underline"
                          style="color: var(--pine-ink);"
                        >
                          + Button
                        </button>
                      </div>
                      {#each card.buttons as cbtn, bIdx (bIdx)}
                        <div class="flex items-center gap-1">
                          <input
                            type="text"
                            bind:value={cbtn.id}
                            placeholder="id"
                            class="w-24 px-2 py-1 text-[11px] mono-data field-control"
                          />
                          <input
                            type="text"
                            bind:value={cbtn.title}
                            placeholder="Label"
                            class="flex-1 px-2 py-1 text-[11px] field-control"
                          />
                          <button
                            type="button"
                            onclick={() => removeCardButton(cIdx, bIdx)}
                            class="p-1 text-[var(--ink-muted)] hover:text-[var(--danger-text)]"
                            aria-label="Remove card button"
                          >
                            <Icon name="x" class="w-3 h-3" />
                          </button>
                        </div>
                      {/each}
                    </div>
                  </div>
                {/each}
              </div>
            {/if}
          </div>
        </div>
      {:else if activeTab === 'presence'}
        <div class="space-y-4">
          <div>
            <label for="pres-type" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              Global Account Presence
            </label>
            <select id="pres-type" bind:value={presenceType} class="w-full pl-3 pr-7 py-2 text-[13px] field-control">
              <option value="available">Available (Online)</option>
              <option value="unavailable">Unavailable (Offline)</option>
            </select>
          </div>

          <div class="pt-3 border-t space-y-2" style="border-color: var(--border-hairline);">
            <div class="text-xs font-medium text-[var(--ink-primary)]">Chat Typing Indicator</div>
            <div class="flex flex-wrap gap-2">
              <input
                type="text"
                bind:value={phone}
                onkeydown={(e) => {
                  if (e.key === 'Enter') {
                    e.preventDefault();
                    void triggerChatPresence();
                  }
                }}
                placeholder="Target phone or JID"
                class="flex-1 min-w-[180px] px-3 py-2 text-[13px] mono-data field-control"
              />
              <select bind:value={chatPresenceAction} class="pl-3 pr-7 py-2 text-xs field-control">
                <option value="start">Start typing</option>
                <option value="stop">Stop typing</option>
              </select>
              <button
                type="button"
                onclick={() => void triggerChatPresence()}
                class="px-3 py-2 text-xs font-medium btn-secondary"
              >
                Send Typing
              </button>
            </div>
          </div>
        </div>
      {/if}

      <!-- Progressive Disclosure: Optional Fields, Metadata & Idempotency -->
      {#if activeTab !== 'presence'}
        <div class="surface-inset overflow-hidden">
          <button
            type="button"
            onclick={() => (showOptionalFields = !showOptionalFields)}
            aria-expanded={showOptionalFields}
            class="w-full px-4 py-2.5 flex items-center justify-between text-xs font-semibold text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
          >
            <span class="inline-flex items-center gap-2">
              <Icon name="sliders" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
              Optional Fields &amp; Delivery Flags
            </span>
            <span class="inline-flex items-center gap-2 text-[11px] font-normal text-[var(--ink-secondary)]">
              {#if idempotencyKey.trim() || replyMessageId.trim() || mentionsText.trim() || durationSecs.trim()}
                <span class="mono-data text-[var(--pine-ink)]">Configured</span>
              {/if}
              <Icon
                name="chevron-down"
                class={`w-3.5 h-3.5 transition-transform ${showOptionalFields ? 'rotate-180' : ''}`}
              />
            </span>
          </button>

          {#if showOptionalFields}
            <div class="px-4 pb-4 pt-2 border-t space-y-3" style="border-color: var(--border-hairline);">
              {#if activeTab === 'text'}
                <div>
                  <label for="send-mentions" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                    Mentions <span class="text-[var(--ink-muted)] font-normal">(comma-separated phones or JIDs)</span>
                  </label>
                  <input
                    id="send-mentions"
                    type="text"
                    bind:value={mentionsText}
                    placeholder="14155550101, 14155550102@s.whatsapp.net"
                    class="w-full px-3 py-1.5 text-xs mono-data field-control"
                  />
                </div>
              {/if}

              {#if isMediaTab(activeTab)}
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div>
                    <label for="media-filename" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Filename <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
                    </label>
                    <input
                      id="media-filename"
                      type="text"
                      bind:value={mediaFilename}
                      placeholder="sample.bin"
                      class="w-full px-3 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                  <div>
                    <label for="media-mime" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      MIME Type <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
                    </label>
                    <input
                      id="media-mime"
                      type="text"
                      bind:value={mediaMimeType}
                      placeholder={activeTab === 'image' ? 'image/png' : 'application/octet-stream'}
                      class="w-full px-3 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                </div>

                {#if activeTab === 'audio' || activeTab === 'video'}
                  <div class="w-56">
                    <label for="media-dur" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Playback Duration (seconds)
                    </label>
                    <input
                      id="media-dur"
                      type="number"
                      min="1"
                      bind:value={mediaDurationSecs}
                      placeholder="e.g. 15"
                      class="w-full px-3 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                {/if}

                <div class="flex flex-wrap gap-4 pt-1">
                  <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
                    <input type="checkbox" bind:checked={compressMedia} class="rounded accent-[var(--pine-accent)]" />
                    <span>Compress Media</span>
                  </label>
                  <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
                    <input type="checkbox" bind:checked={viewOnce} class="rounded accent-[var(--pine-accent)]" />
                    <span>View Once</span>
                  </label>
                  {#if activeTab === 'audio'}
                    <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
                      <input type="checkbox" bind:checked={isVoiceNote} class="rounded accent-[var(--pine-accent)]" />
                      <span>Voice Note (PTT)</span>
                    </label>
                  {/if}
                </div>
              {/if}

              {#if activeTab === 'text' || isMediaTab(activeTab)}
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div>
                    <label for="send-reply-id" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Reply Message ID
                    </label>
                    <input
                      id="send-reply-id"
                      type="text"
                      bind:value={replyMessageId}
                      placeholder="3EB0..."
                      class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                  <div>
                    <label for="send-ephemeral-dur" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Ephemeral Duration (sec)
                    </label>
                    <input
                      id="send-ephemeral-dur"
                      type="number"
                      min="0"
                      bind:value={durationSecs}
                      placeholder="0 (Off) or 86400 / 604800"
                      class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                </div>
              {/if}

              <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
                <input type="checkbox" bind:checked={isForwarded} class="rounded accent-[var(--pine-accent)]" />
                <span>Mark as Forwarded</span>
              </label>

              <div>
                <label for="send-idem" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Idempotency-Key <span class="text-[var(--ink-muted)] font-normal">(optional deduplication header)</span>
                </label>
                <div class="flex gap-2">
                  <input
                    id="send-idem"
                    type="text"
                    bind:value={idempotencyKey}
                    placeholder="UUID or custom deduplication key"
                    class="flex-1 px-3 py-1.5 text-xs mono-data field-control"
                  />
                  <button
                    type="button"
                    onclick={() => (idempotencyKey = generateIdempotencyKey())}
                    class="px-3 py-1.5 text-xs font-medium btn-secondary"
                  >
                    Generate UUID
                  </button>
                </div>
              </div>
            </div>
          {/if}
        </div>

        <!-- Schedule & Recurrence Progressive Disclosure -->
        <div class="surface-inset p-4 space-y-3">
          <div class="flex items-center justify-between gap-2">
            <div class="flex items-center gap-2">
              <Icon name="clock" class="w-4 h-4 text-[var(--ink-secondary)]" />
              <span class="text-xs font-semibold text-[var(--ink-primary)]">Schedule &amp; Recurrence</span>
            </div>
            <label class="inline-flex items-center gap-2 text-xs font-medium text-[var(--ink-primary)] cursor-pointer">
              <span>Enabled</span>
              <input
                type="checkbox"
                bind:checked={enableSchedule}
                class="rounded accent-[var(--pine-accent)]"
              />
            </label>
          </div>

          {#if enableSchedule}
            <div class="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-1">
              <div>
                <label for="sched-at" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Start Date &amp; Time
                </label>
                <input
                  id="sched-at"
                  type="datetime-local"
                  bind:value={scheduledAtLocal}
                  required={enableSchedule}
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                />
              </div>
              <div>
                <label for="sched-tz" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  IANA Timezone
                </label>
                <input
                  id="sched-tz"
                  type="text"
                  bind:value={timezone}
                  placeholder="UTC"
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                />
              </div>
            </div>

            <div>
              <div class="text-xs font-medium text-[var(--ink-secondary)] mb-1.5">Recurrence</div>
              <div
                class="inline-flex flex-wrap gap-1 p-1 rounded-md border"
                style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
              >
                {#each ['once', 'daily', 'weekly', 'monthly'] as rec (rec)}
                  <button
                    type="button"
                    onclick={() => (recurrence = rec as typeof recurrence)}
                    class="px-3 py-1 rounded text-xs font-medium capitalize transition-colors hover:text-[var(--ink-primary)]"
                    style={recurrence === rec
                      ? 'background-color: var(--pine-600); color: #FFFFFF; font-weight: 600;'
                      : 'color: var(--ink-secondary);'}
                  >
                    {rec}
                  </button>
                {/each}
              </div>
            </div>

            {#if recurrence === 'weekly'}
              <div>
                <div class="text-xs font-medium text-[var(--ink-secondary)] mb-1.5">Repeat On</div>
                <div class="flex flex-wrap gap-1.5">
                  {#each weekdayOptions as wd (wd.value)}
                    {@const selected = weekdays.includes(wd.value)}
                    <button
                      type="button"
                      onclick={() => toggleWeekday(wd.value)}
                      class={`px-2.5 py-1 rounded-md border text-xs font-medium transition-colors ${
                        selected ? '' : 'hover:bg-[var(--bg-hover)]'
                      }`}
                      style={selected
                        ? 'background-color: var(--pine-600); border-color: var(--pine-700); color: #FFFFFF;'
                        : 'background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);'}
                    >
                      {wd.label}
                    </button>
                  {/each}
                </div>
              </div>
            {:else if recurrence === 'monthly'}
              <div class="w-44">
                <label for="sched-dom" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Day of Month (1-31)
                </label>
                <input
                  id="sched-dom"
                  type="number"
                  min="1"
                  max="31"
                  bind:value={dayOfMonth}
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                />
              </div>
            {/if}

            <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div>
                <label for="sched-end" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  End At <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
                </label>
                <input
                  id="sched-end"
                  type="datetime-local"
                  bind:value={endAtLocal}
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                />
              </div>
              <div>
                <label for="sched-lim" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                  Occurrence Limit <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
                </label>
                <input
                  id="sched-lim"
                  type="number"
                  min="1"
                  bind:value={occurrenceLimit}
                  placeholder="Unlimited"
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                />
              </div>
            </div>
          {/if}
        </div>
      {/if}

      <div
        class="pt-3 border-t flex flex-wrap items-center justify-between gap-3"
        style="border-color: var(--border-hairline);"
      >
        <div class="text-xs mono-data text-[var(--ink-secondary)]">
          Slot: {appStore.activeDeviceId || 'none'}
          {#if activeTab === 'interactive'}
            &middot; {interactiveCards.length} cards &middot; {interactiveButtons.filter((b) => b.id && b.title).length} buttons
          {/if}
        </div>
        <button
          type="submit"
          disabled={submitting || !appStore.activeDeviceId}
          class="inline-flex items-center gap-1.5 px-4 py-2 text-xs font-semibold btn-primary"
        >
          <Icon name="send" class="w-3.5 h-3.5" />
          {submitting ? 'Dispatching...' : enableSchedule ? 'Queue Scheduled Send' : 'Dispatch Message'}
        </button>
      </div>
    </form>

    <!-- Right (38.2%): Live Dispatch Summary, Payload Preview & Outcome Inspector -->
    <aside class="space-y-4">
      <!-- Live Dispatch Summary & Payload Preview -->
      <div class="surface-card p-4 space-y-3">
        <div class="flex items-center justify-between gap-2">
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Dispatch Summary &amp; Preview
          </h2>
          <span
            class="px-2 py-0.5 rounded border text-[11px] mono-data"
            style={enableSchedule
              ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);'
              : 'background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);'}
          >
            {enableSchedule ? recurrence : 'immediate'}
          </span>
        </div>

        <dl class="grid grid-cols-2 gap-2 text-xs">
          <div class="surface-inset p-2.5">
            <dt class="text-[var(--ink-muted)]">Target Slot</dt>
            <dd class="mono-data font-medium text-[var(--ink-primary)] mt-0.5 truncate">
              {appStore.activeDeviceId || 'none'}
            </dd>
          </div>
          <div class="surface-inset p-2.5">
            <dt class="text-[var(--ink-muted)]">Idempotency</dt>
            <dd class="mono-data font-medium text-[var(--ink-primary)] mt-0.5 truncate">
              {idempotencyKey.trim() || 'auto / none'}
            </dd>
          </div>
        </dl>

        {#if enableSchedule}
          <div
            class="p-2.5 rounded-md border text-xs space-y-0.5"
            style="background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);"
          >
            <div class="font-semibold">Schedule Rule</div>
            <div class="mono-data text-[11px] text-[var(--ink-primary)]">{scheduleSummaryText}</div>
          </div>
        {/if}

        <div>
          <div class="text-xs font-medium text-[var(--ink-secondary)] mb-1.5">
            Payload Preview
          </div>
          <pre
            class="surface-inset p-3 text-[11px] mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-words max-h-60"
          >{JSON.stringify(payloadPreview, null, 2)}</pre>
        </div>
      </div>

      <!-- Live JSON Outcome Inspector -->
      <div class="surface-card p-4 space-y-3">
        <div class="flex items-center justify-between gap-2">
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Live JSON Outcome
          </h2>
          {#if lastStatus !== null}
            <span
              class="px-2 py-0.5 rounded-full text-[11px] mono-data font-semibold border"
              style={lastStatus < 400
                ? 'background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);'
                : 'background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);'}
            >
              HTTP {lastStatus}
            </span>
          {/if}
        </div>

        {#if lastError}
          <div
            class="p-3 rounded-md border text-xs mono-data overflow-x-auto whitespace-pre-wrap break-words"
            style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
          >
            {lastError}
          </div>
        {:else if lastResult}
          <pre
            class="surface-inset p-3 text-xs mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-words max-h-80"
          >{JSON.stringify(lastResult, null, 2)}</pre>
        {:else}
          <div class="surface-inset p-5 text-center text-xs text-[var(--ink-secondary)]">
            Dispatch a payload to inspect the API envelope response.
          </div>
        {/if}
      </div>
    </aside>
  </div>
</div>
