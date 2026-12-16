<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import {
    formatDuration,
    formatTime,
    generateIdempotencyKey,
    normalizeLocalDateTime,
  } from '../lib/format';
  import type {
    BlastPreview,
    BlastRecipient,
    BlastSummary,
    ScheduledSend,
  } from '../lib/types';

  let subTab = $state<'blasts' | 'schedules'>('blasts');

  // Blast form
  let blastName = $state('');
  let messageType = $state<'text' | 'image' | 'video' | 'file'>('text');
  let template = $state('Hello {{name}}, your order {{order_id}} is confirmed.');
  let csvFile = $state<File | null>(null);
  let mediaSource = $state<'file' | 'url' | 'base64'>('file');
  let mediaFile = $state<File | null>(null);
  let mediaUrl = $state('');
  let contentBase64 = $state('');
  let intervalSeconds = $state(5);
  let scheduledAtLocal = $state('');
  let timezone = $state(
    typeof Intl !== 'undefined' ? Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC' : 'UTC',
  );
  let senderRef = $state('');
  let idempotencyKey = $state('');
  let showAdvancedOptions = $state(false);

  let preview = $state<BlastPreview | null>(null);
  let previewLoading = $state(false);
  let creating = $state(false);

  // Blast list & recipients
  let blasts = $state<BlastSummary[]>([]);
  let blastsLoading = $state(false);
  let selectedBlast = $state<BlastSummary | null>(null);
  let recipients = $state<BlastRecipient[]>([]);
  let recipientFilter = $state('');
  let recipientsLoading = $state(false);

  // Schedules
  let schedules = $state<ScheduledSend[]>([]);
  let schedulesLoading = $state(false);
  let scheduleFilter = $state('');
  let selectedSchedule = $state<ScheduledSend | null>(null);
  let scheduleDetailLoading = $state(false);

  let estimatedDurationSecs = $derived(
    preview ? preview.total_recipients * Math.min(60, Math.max(2, intervalSeconds)) : 0,
  );

  function buildBlastFormData(includeScheduleAndRef: boolean): FormData {
    if (!csvFile) {
      throw new Error('Please upload a UTF-8 recipients CSV file');
    }
    const fd = new FormData();
    fd.set('recipients_csv', csvFile);
    fd.set('name', blastName.trim() || 'Untitled Blast');
    fd.set('message_type', messageType);
    fd.set('template', template);
    if (messageType !== 'text') {
      if (mediaSource === 'file' && mediaFile) {
        fd.set(messageType, mediaFile);
      } else if (mediaSource === 'url' && mediaUrl.trim()) {
        fd.set('media_url', mediaUrl.trim());
      } else if (mediaSource === 'base64' && contentBase64.trim()) {
        fd.set('content_base64', contentBase64.trim());
      }
    }
    if (includeScheduleAndRef) {
      fd.set('interval_seconds', String(Math.min(60, Math.max(2, intervalSeconds))));
      const refToUse = senderRef.trim() || preview?.sender_ref || appStore.activeDevice?.sender_ref || '';
      if (refToUse) {
        fd.set('sender_ref', refToUse);
      }
      if (scheduledAtLocal) {
        fd.set('scheduled_at', normalizeLocalDateTime(scheduledAtLocal));
        fd.set('timezone', timezone.trim() || 'UTC');
      }
    }
    return fd;
  }

  async function handlePreview() {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    previewLoading = true;
    try {
      const fd = buildBlastFormData(false);
      const res = await api.previewBlast(devId, fd);
      preview = res;
      if (res.sender_ref) {
        senderRef = res.sender_ref;
      }
      appStore.notifySuccess(
        'CSV preview ready',
        `${res.total_recipients} recipients (${res.skipped_duplicates} duplicate(s) skipped)`,
      );
    } catch (err) {
      appStore.notifyError('Preview failed', err instanceof Error ? err.message : String(err));
    } finally {
      previewLoading = false;
    }
  }

  async function handleLaunchBlast(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    creating = true;
    try {
      const fd = buildBlastFormData(true);
      const created = await api.createBlast(devId, fd, idempotencyKey.trim() || undefined);
      appStore.notifySuccess('Blast queued', created.name);
      preview = null;
      blastName = '';
      idempotencyKey = '';
      await loadBlasts();
      selectedBlast = created;
      await loadRecipients(created.id);
    } catch (err) {
      appStore.notifyError('Launch failed', err instanceof Error ? err.message : String(err));
    } finally {
      creating = false;
    }
  }

  async function loadBlasts() {
    const devId = appStore.activeDeviceId;
    if (!devId) {
      blasts = [];
      return;
    }
    blastsLoading = true;
    try {
      const res = await api.listBlasts(devId, { limit: 50 });
      blasts = res.data;
      if (selectedBlast) {
        const updated = res.data.find((b) => b.id === selectedBlast?.id);
        if (updated) selectedBlast = updated;
      }
    } catch (err) {
      appStore.notifyError('Failed to load blasts', err instanceof Error ? err.message : String(err));
    } finally {
      blastsLoading = false;
    }
  }

  async function loadRecipients(blastId: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    recipientsLoading = true;
    try {
      const res = await api.getBlastRecipients(devId, blastId, {
        limit: 100,
        status: recipientFilter || undefined,
      });
      recipients = res.data;
    } catch (err) {
      appStore.notifyError('Failed to load recipients', err instanceof Error ? err.message : String(err));
    } finally {
      recipientsLoading = false;
    }
  }

  async function inspectBlast(blast: BlastSummary) {
    selectedBlast = blast;
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    const [detailRes] = await Promise.allSettled([
      api.getBlast(devId, blast.id),
      loadRecipients(blast.id),
    ]);
    if (detailRes.status === 'fulfilled' && selectedBlast?.id === blast.id) {
      selectedBlast = detailRes.value;
    }
  }

  async function inspectSchedule(id: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    scheduleDetailLoading = true;
    try {
      selectedSchedule = await api.getSchedule(devId, id);
    } catch (err) {
      appStore.notifyError(
        'Failed to load schedule details',
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      scheduleDetailLoading = false;
    }
  }

  function prettyJson(raw: string): string {
    try {
      return JSON.stringify(JSON.parse(raw), null, 2);
    } catch {
      return raw;
    }
  }

  async function blastAction(id: string, action: 'pause' | 'resume' | 'cancel') {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    try {
      if (action === 'pause') await api.pauseBlast(devId, id);
      else if (action === 'resume') await api.resumeBlast(devId, id);
      else await api.cancelBlast(devId, id);
      appStore.notifySuccess(`Blast ${action}d`);
      await loadBlasts();
      if (selectedBlast?.id === id) await loadRecipients(id);
    } catch (err) {
      appStore.notifyError(`Failed to ${action}`, err instanceof Error ? err.message : String(err));
    }
  }

  async function loadSchedules() {
    const devId = appStore.activeDeviceId;
    if (!devId) {
      schedules = [];
      return;
    }
    schedulesLoading = true;
    try {
      const res = await api.listSchedules(devId, {
        limit: 100,
        status: scheduleFilter || undefined,
      });
      schedules = res.data;
    } catch (err) {
      appStore.notifyError(
        'Failed to load schedules',
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      schedulesLoading = false;
    }
  }

  async function scheduleAction(id: string, action: 'pause' | 'resume' | 'cancel') {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    try {
      if (action === 'pause') await api.pauseSchedule(devId, id);
      else if (action === 'resume') await api.resumeSchedule(devId, id);
      else await api.cancelSchedule(devId, id);
      appStore.notifySuccess(`Schedule ${action}d`);
      await loadSchedules();
      if (selectedSchedule?.id === id) {
        await inspectSchedule(id);
      }
    } catch (err) {
      appStore.notifyError(`Failed to ${action}`, err instanceof Error ? err.message : String(err));
    }
  }

  function totalCount(b: BlastSummary): number {
    return Math.max(
      1,
      b.pending + b.sending + b.sent + b.failed + b.unknown + b.cancelled,
    );
  }

  function statusBadgeStyle(status: string): string {
    switch (status) {
      case 'running':
      case 'sending':
        return 'background-color: var(--info-bg); border-color: var(--info-border); color: var(--info-text);';
      case 'completed':
      case 'sent':
        return 'background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);';
      case 'paused':
      case 'queued':
      case 'pending':
        return 'background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);';
      case 'failed':
      case 'unknown':
        return 'background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);';
      default:
        return 'background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);';
    }
  }

  $effect(() => {
    const devId = appStore.activeDeviceId;
    preview = null;
    selectedBlast = null;
    selectedSchedule = null;
    recipients = [];
    senderRef = '';
    if (devId) {
      void loadBlasts();
      void loadSchedules();
    } else {
      blasts = [];
      schedules = [];
    }
  });

  $effect(() => {
    const activeRef = appStore.activeDevice?.sender_ref ?? '';
    if (!preview) {
      senderRef = activeRef;
    }
  });

  $effect(() => {
    const hasActive = blasts.some((b) => b.status === 'running' || b.status === 'queued');
    if (!hasActive) return;
    const timer = setInterval(() => {
      void loadBlasts();
      if (selectedBlast) void loadRecipients(selectedBlast.id);
    }, 4000);
    return () => clearInterval(timer);
  });
</script>

<div class="page-shell">
  <!-- Clean Header -->
  <header class="page-header">
    <div>
      <h1>Blast Campaigns &amp; Scheduler</h1>
      <p>
        Two-step CSV blast campaigns with sender-ref lock and recurring scheduled sends queue.
      </p>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <div
        role="tablist"
        aria-label="Blast workspace mode"
        class="inline-flex p-1 rounded-md border"
        style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
      >
        <button
          type="button"
          role="tab"
          aria-selected={subTab === 'blasts'}
          onclick={() => (subTab = 'blasts')}
          class="px-3 py-1 rounded text-xs font-medium transition-colors"
          style={subTab === 'blasts'
            ? 'background-color: var(--bg-surface); color: var(--pine-ink); border: 1px solid var(--border-hairline); font-weight: 600;'
            : 'color: var(--ink-secondary); border: 1px solid transparent;'}
        >
          Blast Campaigns
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={subTab === 'schedules'}
          onclick={() => (subTab = 'schedules')}
          class="px-3 py-1 rounded text-xs font-medium transition-colors tabular-nums"
          style={subTab === 'schedules'
            ? 'background-color: var(--bg-surface); color: var(--pine-ink); border: 1px solid var(--border-hairline); font-weight: 600;'
            : 'color: var(--ink-secondary); border: 1px solid transparent;'}
        >
          Scheduled Queue ({schedules.length})
        </button>
      </div>

      <button
        type="button"
        onclick={() => {
          void loadBlasts();
          void loadSchedules();
        }}
        disabled={!appStore.activeDeviceId}
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <Icon name="refresh" class={`w-3.5 h-3.5 ${blastsLoading || schedulesLoading ? 'animate-spin' : ''}`} />
        Refresh
      </button>
    </div>
  </header>

  {#if !appStore.activeDeviceId}
    <div class="surface-card p-10 text-center space-y-2">
      <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">No Active Device Selected</h2>
      <p class="text-[13px] text-[var(--ink-secondary)]">
        Select a paired device slot in the top strip to manage blasts and scheduled sends.
      </p>
    </div>
  {:else if subTab === 'blasts'}
    <div class="golden-split-reverse items-start">
      <!-- Left (61.8%): Campaign Builder, Active Campaigns & Recipient Drill-down -->
      <div class="space-y-4">
        <!-- Two-Step CSV Blast Builder -->
        <form onsubmit={handleLaunchBlast} class="surface-card p-5 space-y-4">
          <div class="flex items-center justify-between gap-2">
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              Campaign Builder
            </h2>
            <span
              class="px-2 py-0.5 rounded border text-[11px] mono-data"
              style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
            >
              POST /send/blasts
            </span>
          </div>

          <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
            <div>
              <label for="b-name" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                Campaign Name
              </label>
              <input
                id="b-name"
                type="text"
                bind:value={blastName}
                required
                placeholder="Q2 Order Dispatch Notice"
                class="w-full px-3 py-1.5 text-xs field-control"
              />
            </div>
            <div>
              <label for="b-type" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                Payload Type
              </label>
              <select id="b-type" bind:value={messageType} class="w-full px-3 py-1.5 text-xs field-control">
                <option value="text">Text</option>
                <option value="image">Image + Caption</option>
                <option value="video">Video + Caption</option>
                <option value="file">Document / File</option>
              </select>
            </div>
          </div>

          <div>
            <label for="b-csv" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              UTF-8 CSV Upload <span class="text-[var(--ink-muted)] font-normal">(requires `phone` column)</span>
            </label>
            <input
              id="b-csv"
              type="file"
              accept=".csv,text/csv"
              onchange={(e) => {
                csvFile = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
                preview = null;
              }}
              class="block w-full text-xs text-[var(--ink-secondary)] file:mr-3 file:py-1.5 file:px-3 file:rounded-md file:border file:border-[var(--border-strong)] file:bg-[var(--bg-inset)] file:text-xs file:font-medium hover:file:bg-[var(--bg-hover)]"
            />
          </div>

          {#if messageType !== 'text'}
            <div class="surface-inset p-3 space-y-2.5">
              <div class="flex items-center justify-between gap-2">
                <span class="text-xs font-medium text-[var(--ink-primary)]">
                  Media Attachment ({messageType})
                </span>
                <div class="inline-flex gap-1">
                  {#each ['file', 'url', 'base64'] as src (src)}
                    <button
                      type="button"
                      onclick={() => (mediaSource = src as typeof mediaSource)}
                      class="px-2 py-0.5 rounded text-[11px] font-medium border uppercase"
                      style={mediaSource === src
                        ? 'background-color: var(--pine-600); border-color: var(--pine-700); color: #FFFFFF;'
                        : 'background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-secondary);'}
                    >
                      {src}
                    </button>
                  {/each}
                </div>
              </div>

              {#if mediaSource === 'file'}
                <input
                  type="file"
                  onchange={(e) => {
                    mediaFile = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
                  }}
                  class="block w-full text-xs text-[var(--ink-secondary)] file:mr-3 file:py-1 file:px-2.5 file:rounded-md file:border file:border-[var(--border-strong)] file:bg-[var(--bg-surface)] file:text-xs"
                />
              {:else if mediaSource === 'url'}
                <input
                  type="url"
                  bind:value={mediaUrl}
                  placeholder="https://example.com/media-asset"
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                />
              {:else}
                <textarea
                  rows="2"
                  bind:value={contentBase64}
                  placeholder="Base64 payload (or data:...;base64,...)"
                  class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                ></textarea>
              {/if}
            </div>
          {/if}

          <div>
            <label for="b-tpl" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              Message Template <span class="text-[var(--ink-muted)] font-normal">(variables: &#123;&#123;name&#125;&#125;, &#123;&#123;order_id&#125;&#125;)</span>
            </label>
            <textarea
              id="b-tpl"
              rows="3"
              bind:value={template}
              required
              class="w-full px-3 py-2 text-xs mono-data field-control"
            ></textarea>
          </div>

          <div class="surface-inset p-3 space-y-1.5">
            <div class="flex items-center justify-between">
              <label for="b-int" class="text-xs font-medium text-[var(--ink-primary)]">
                Interval Throttle
              </label>
              <span
                class="px-2 py-0.5 rounded border text-xs mono-data font-semibold"
                style="background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);"
              >
                {intervalSeconds}s / message
              </span>
            </div>
            <input
              id="b-int"
              type="range"
              min="2"
              max="60"
              bind:value={intervalSeconds}
              class="w-full accent-[var(--pine-accent)]"
            />
            <div class="flex justify-between text-[11px] text-[var(--ink-secondary)] tabular-nums">
              <span>2s (Fast)</span>
              <span>
                {preview ? `Est. duration: ${formatDuration(estimatedDurationSecs)}` : 'Preview CSV for duration'}
              </span>
              <span>60s (Conservative)</span>
            </div>
          </div>

          <!-- Progressive Disclosure: Schedule, Sender Ref Lock & Idempotency-Key -->
          <div class="surface-inset overflow-hidden">
            <button
              type="button"
              onclick={() => (showAdvancedOptions = !showAdvancedOptions)}
              aria-expanded={showAdvancedOptions}
              class="w-full px-3.5 py-2.5 flex items-center justify-between text-xs font-semibold text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
            >
              <span class="inline-flex items-center gap-2">
                <Icon name="sliders" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
                Schedule, Sender Ref Lock &amp; Idempotency
              </span>
              <span class="inline-flex items-center gap-2 text-[11px] font-normal text-[var(--ink-secondary)]">
                {#if senderRef.trim() || scheduledAtLocal || idempotencyKey.trim()}
                  <span class="mono-data font-medium" style="color: var(--pine-ink);">Configured</span>
                {/if}
                <Icon
                  name="chevron-down"
                  class={`w-3.5 h-3.5 transition-transform ${showAdvancedOptions ? 'rotate-180' : ''}`}
                />
              </span>
            </button>

            {#if showAdvancedOptions}
              <div class="px-3.5 pb-3.5 pt-2 border-t space-y-3" style="border-color: var(--border-hairline);">
                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div>
                    <label for="b-sched" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Schedule Start <span class="text-[var(--ink-muted)] font-normal">(optional)</span>
                    </label>
                    <input
                      id="b-sched"
                      type="datetime-local"
                      bind:value={scheduledAtLocal}
                      class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                  <div>
                    <label for="b-tz" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Timezone
                    </label>
                    <input
                      id="b-tz"
                      type="text"
                      bind:value={timezone}
                      class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                </div>

                <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
                  <div>
                    <label for="b-ref" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Sender Ref Lock
                    </label>
                    <input
                      id="b-ref"
                      type="text"
                      bind:value={senderRef}
                      placeholder="Populated on preview"
                      class="w-full px-2.5 py-1.5 text-xs mono-data field-control"
                    />
                  </div>
                  <div>
                    <label for="b-idem" class="block text-xs font-medium text-[var(--ink-secondary)] mb-1">
                      Idempotency-Key
                    </label>
                    <div class="flex gap-1.5">
                      <input
                        id="b-idem"
                        type="text"
                        bind:value={idempotencyKey}
                        placeholder="Optional UUID"
                        class="flex-1 px-2.5 py-1.5 text-xs mono-data field-control"
                      />
                      <button
                        type="button"
                        onclick={() => (idempotencyKey = generateIdempotencyKey())}
                        class="px-2.5 py-1.5 text-xs font-medium btn-secondary"
                      >
                        Gen
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            {/if}
          </div>

          <div class="flex flex-wrap items-center gap-2 pt-1">
            <button
              type="button"
              onclick={() => void handlePreview()}
              disabled={previewLoading || !csvFile}
              class="flex-1 py-2 px-3 text-xs font-semibold btn-secondary"
            >
              {previewLoading ? 'Validating CSV...' : 'Preview & Lock Sender Ref'}
            </button>
            <button
              type="submit"
              disabled={creating || !csvFile}
              class="flex-1 py-2 px-3 text-xs font-semibold btn-primary inline-flex items-center justify-center gap-1.5"
            >
              <Icon name="blast" class="w-3.5 h-3.5" />
              {creating ? 'Launching...' : 'Launch Blast'}
            </button>
          </div>
        </form>

        <!-- Active & Historical Blasts -->
        <div class="surface-card overflow-hidden">
          <div
            class="px-5 py-3.5 border-b flex items-center justify-between"
            style="border-color: var(--border-hairline);"
          >
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              Active Campaigns &amp; Progress ({blasts.length})
            </h2>
            <span class="text-xs text-[var(--ink-secondary)] tabular-nums">
              {blasts.filter((b) => b.status === 'running').length} active &middot;
              {blasts.filter((b) => b.status === 'paused').length} paused
            </span>
          </div>

          {#if blasts.length === 0}
            <div class="p-8 text-center text-xs text-[var(--ink-secondary)]">
              No blast campaigns queued for this device slot yet.
            </div>
          {:else}
            <div class="divide-y divide-[var(--border-hairline)]">
              {#each blasts as b (b.id)}
                {@const total = totalCount(b)}
                {@const selected = selectedBlast?.id === b.id}
                <div
                  class="p-4 space-y-2.5 transition-colors"
                  style={selected ? 'background-color: var(--pine-soft);' : ''}
                >
                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <button
                      type="button"
                      onclick={() => void inspectBlast(b)}
                      class="text-left min-w-0"
                    >
                      <div class="flex items-center gap-2 flex-wrap">
                        <span class="text-sm font-semibold text-[var(--ink-primary)]">{b.name}</span>
                        <span
                          class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                          style={statusBadgeStyle(b.status)}
                        >
                          {b.status}
                        </span>
                      </div>
                      <div class="text-xs mono-data text-[var(--ink-secondary)] mt-0.5">
                        {b.message_type} &middot; {b.interval_seconds}s &middot; {formatTime(b.created_at)}
                      </div>
                    </button>

                    <div class="flex items-center gap-1.5">
                      {#if b.status === 'running' || b.status === 'queued'}
                        <button
                          type="button"
                          onclick={() => void blastAction(b.id, 'pause')}
                          class="px-2.5 py-1 text-xs font-medium btn-secondary inline-flex items-center gap-1"
                        >
                          <Icon name="pause" class="w-3 h-3" />
                          Pause
                        </button>
                      {:else if b.status === 'paused'}
                        <button
                          type="button"
                          onclick={() => void blastAction(b.id, 'resume')}
                          class="px-2.5 py-1 text-xs font-semibold btn-primary inline-flex items-center gap-1"
                        >
                          <Icon name="play" class="w-3 h-3" />
                          Resume
                        </button>
                      {/if}
                      {#if b.status !== 'completed' && b.status !== 'cancelled'}
                        <button
                          type="button"
                          onclick={() => void blastAction(b.id, 'cancel')}
                          class="px-2.5 py-1 text-xs font-medium btn-danger"
                        >
                          Cancel
                        </button>
                      {/if}
                    </div>
                  </div>

                  <div
                    class="h-2 w-full rounded-full overflow-hidden flex"
                    style="background-color: var(--bg-inset);"
                  >
                    <div style={`width: ${(b.sent / total) * 100}%; background-color: var(--pine-600);`}></div>
                    <div style={`width: ${(b.sending / total) * 100}%; background-color: var(--info-text);`}></div>
                    <div style={`width: ${(b.failed / total) * 100}%; background-color: var(--danger-text);`}></div>
                    <div style={`width: ${(b.unknown / total) * 100}%; background-color: var(--warn-text);`}></div>
                    <div style={`width: ${(b.cancelled / total) * 100}%; background-color: var(--ink-muted);`}></div>
                  </div>

                  <div class="flex flex-wrap items-center gap-3 text-xs mono-data text-[var(--ink-secondary)]">
                    <span style="color: var(--ok-text);">{b.sent} Sent</span>
                    <span>{b.pending} Pending</span>
                    {#if b.sending > 0}<span style="color: var(--info-text);">{b.sending} Sending</span>{/if}
                    {#if b.failed > 0}<span style="color: var(--danger-text);">{b.failed} Failed</span>{/if}
                    {#if b.unknown > 0}<span style="color: var(--warn-text);">{b.unknown} Unknown</span>{/if}
                    {#if b.cancelled > 0}<span>{b.cancelled} Cancelled</span>{/if}
                  </div>

                  {#if b.last_error}
                    <div
                      class="px-2.5 py-1.5 rounded border text-xs mono-data break-words"
                      style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
                    >
                      {b.last_error}
                    </div>
                  {/if}
                </div>
              {/each}
            </div>
          {/if}
        </div>

        <!-- Recipient Drill-down Table -->
        {#if selectedBlast}
          <div class="surface-card overflow-hidden">
            <div
              class="px-5 py-3 border-b flex flex-wrap items-center justify-between gap-2"
              style="border-color: var(--border-hairline);"
            >
              <h3 class="text-sm font-semibold text-[var(--ink-primary)]">
                Recipient Drill-down &middot; <span class="mono-data">{selectedBlast.name}</span>
              </h3>
              <select
                bind:value={recipientFilter}
                onchange={() => selectedBlast && void loadRecipients(selectedBlast.id)}
                class="px-2.5 py-1 text-xs field-control"
                aria-label="Filter recipients by status"
              >
                <option value="">All statuses</option>
                <option value="pending">Pending</option>
                <option value="sending">Sending</option>
                <option value="sent">Sent</option>
                <option value="failed">Failed</option>
                <option value="unknown">Unknown</option>
                <option value="cancelled">Cancelled</option>
              </select>
            </div>

            <div class="max-h-72 overflow-auto">
              {#if recipientsLoading && recipients.length === 0}
                <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">Loading recipients...</div>
              {:else if recipients.length === 0}
                <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">No recipients match filter.</div>
              {:else}
                <table class="w-full text-left text-xs">
                  <thead style="background-color: var(--bg-inset); color: var(--ink-secondary);">
                    <tr>
                      <th class="px-4 py-2 font-semibold">#</th>
                      <th class="px-4 py-2 font-semibold">Phone / JID</th>
                      <th class="px-4 py-2 font-semibold">Rendered Body</th>
                      <th class="px-4 py-2 font-semibold">Status</th>
                      <th class="px-4 py-2 font-semibold">Error / Msg ID</th>
                    </tr>
                  </thead>
                  <tbody class="divide-y divide-[var(--border-hairline)]">
                    {#each recipients as r (r.row_num)}
                      <tr>
                        <td class="px-4 py-2 mono-data text-[var(--ink-muted)]">{r.row_num}</td>
                        <td class="px-4 py-2 mono-data text-[var(--ink-primary)]">
                          {r.resolved_jid || r.phone}
                        </td>
                        <td class="px-4 py-2 text-[var(--ink-secondary)] truncate max-w-[200px]">
                          {r.message}
                        </td>
                        <td class="px-4 py-2">
                          <span
                            class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                            style={statusBadgeStyle(r.status)}
                          >
                            {r.status}
                          </span>
                        </td>
                        <td class="px-4 py-2 mono-data text-[var(--ink-secondary)] truncate max-w-[180px]">
                          {r.last_error || r.message_id || '—'}
                        </td>
                      </tr>
                    {/each}
                  </tbody>
                </table>
              {/if}
            </div>
          </div>
        {/if}
      </div>

      <!-- Right (38.2%): CSV Preview & Sender Ref Lock + Scheduled Queue Peek -->
      <aside class="space-y-4">
        <div
          class="surface-card p-4 space-y-3"
          style={preview ? 'border-color: var(--pine-accent);' : ''}
        >
          <div class="flex items-center justify-between gap-2">
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              CSV Preview &amp; Sender Lock
            </h2>
            {#if preview?.sender_ref || senderRef}
              <span
                class="inline-flex items-center gap-1 px-2 py-0.5 rounded-md border text-[11px] mono-data font-medium"
                style="background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);"
              >
                <Icon name="lock" class="w-3 h-3" />
                {preview?.sender_ref || senderRef}
              </span>
            {/if}
          </div>

          {#if preview}
            <div class="grid grid-cols-2 gap-2 text-xs tabular-nums">
              <div class="surface-inset p-2.5">
                <div class="text-[var(--ink-muted)]">Total Recipients</div>
                <div class="mono-data font-semibold text-sm text-[var(--ink-primary)] mt-0.5">
                  {preview.total_recipients}
                </div>
              </div>
              <div class="surface-inset p-2.5">
                <div class="text-[var(--ink-muted)]">Skipped Duplicates</div>
                <div class="mono-data font-semibold text-sm mt-0.5" style="color: var(--warn-text);">
                  {preview.skipped_duplicates}
                </div>
              </div>
            </div>

            <div class="max-h-72 overflow-auto border rounded-md" style="border-color: var(--border-hairline);">
              <table class="w-full text-left text-xs">
                <thead style="background-color: var(--bg-inset); color: var(--ink-secondary);">
                  <tr>
                    <th class="px-2.5 py-2 font-semibold">#</th>
                    <th class="px-2.5 py-2 font-semibold">Resolved JID</th>
                    <th class="px-2.5 py-2 font-semibold">Rendered</th>
                  </tr>
                </thead>
                <tbody class="divide-y divide-[var(--border-hairline)]">
                  {#each preview.preview.slice(0, 25) as row (row.row_num)}
                    <tr>
                      <td class="px-2.5 py-1.5 mono-data text-[var(--ink-muted)]">{row.row_num}</td>
                      <td class="px-2.5 py-1.5 mono-data text-[var(--ink-primary)]">{row.resolved_jid}</td>
                      <td class="px-2.5 py-1.5 text-[var(--ink-primary)]">{row.rendered_message}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
          {:else}
            <div class="surface-inset p-5 text-center text-xs text-[var(--ink-secondary)]">
              Upload a CSV and click <strong class="text-[var(--ink-primary)]">Preview &amp; Lock Sender Ref</strong> to validate recipients and rendered templates.
            </div>
          {/if}
        </div>

        <!-- Scheduled Sends Summary -->
        <div class="surface-card overflow-hidden">
          <div
            class="px-4 py-3 border-b flex items-center justify-between gap-2"
            style="border-color: var(--border-hairline);"
          >
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              Scheduled Sends ({schedules.length})
            </h2>
            <button
              type="button"
              onclick={() => (subTab = 'schedules')}
              class="text-xs font-semibold hover:underline"
              style="color: var(--pine-ink);"
            >
              Manage Queue
            </button>
          </div>

          {#if schedules.length === 0}
            <div class="p-5 text-center text-xs text-[var(--ink-secondary)]">
              No scheduled sends queued for this device.
            </div>
          {:else}
            <div class="divide-y divide-[var(--border-hairline)]">
              {#each schedules.slice(0, 5) as s (s.id)}
                <div class="px-4 py-2.5 flex items-center justify-between gap-2 text-xs">
                  <div class="min-w-0">
                    <div class="mono-data text-[var(--ink-primary)] truncate">{s.recipient}</div>
                    <div class="text-[11px] mono-data text-[var(--ink-muted)]">
                      {s.recurrence} &middot; {formatTime(s.next_run_at)}
                    </div>
                  </div>
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-semibold border shrink-0"
                    style={statusBadgeStyle(s.status)}
                  >
                    {s.status}
                  </span>
                </div>
              {/each}
            </div>
          {/if}
        </div>
      </aside>
    </div>
  {:else}
    <!-- Scheduled Queue & Detail Drawer in Golden Ratio Split -->
    <div class="golden-split-reverse items-start">
      <!-- Left (61.8%): Scheduled Sends Queue Table -->
      <div class="surface-card overflow-hidden">
        <div
          class="px-5 py-3.5 border-b flex flex-wrap items-center justify-between gap-3"
          style="border-color: var(--border-hairline);"
        >
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Scheduled Sends Queue ({schedules.length})
          </h2>
          <select
            bind:value={scheduleFilter}
            onchange={() => void loadSchedules()}
            class="px-2.5 py-1 text-xs field-control"
            aria-label="Filter schedules by status"
          >
            <option value="">All statuses</option>
            <option value="pending">Pending</option>
            <option value="running">Running</option>
            <option value="paused">Paused</option>
            <option value="completed">Completed</option>
            <option value="cancelled">Cancelled</option>
            <option value="failed">Failed</option>
          </select>
        </div>

        {#if schedules.length === 0}
          <div class="p-10 text-center text-xs text-[var(--ink-secondary)]">
            {schedulesLoading
              ? 'Loading scheduled sends...'
              : 'No scheduled sends queued for this device. Use Dispatch Studio to create a one-time or recurring schedule.'}
          </div>
        {:else}
          <div class="overflow-x-auto">
            <table class="w-full text-left text-xs">
              <thead style="background-color: var(--bg-inset); color: var(--ink-secondary);">
                <tr>
                  <th class="px-4 py-2.5 font-semibold">Recipient</th>
                  <th class="px-4 py-2.5 font-semibold">Type</th>
                  <th class="px-4 py-2.5 font-semibold">Recurrence / TZ</th>
                  <th class="px-4 py-2.5 font-semibold">Next Run</th>
                  <th class="px-4 py-2.5 font-semibold">Sent</th>
                  <th class="px-4 py-2.5 font-semibold">Status</th>
                  <th class="px-4 py-2.5 font-semibold text-right">Actions</th>
                </tr>
              </thead>
              <tbody class="divide-y divide-[var(--border-hairline)]">
                {#each schedules as s (s.id)}
                  <tr
                    class="hover:bg-[var(--bg-inset)]"
                    style={selectedSchedule?.id === s.id ? 'background-color: var(--pine-soft);' : ''}
                  >
                    <td class="px-4 py-2.5 mono-data text-[var(--ink-primary)]">{s.recipient}</td>
                    <td class="px-4 py-2.5 uppercase font-medium text-[var(--ink-secondary)]">
                      {s.message_type}
                    </td>
                    <td class="px-4 py-2.5 mono-data text-[var(--ink-secondary)]">
                      {s.recurrence} &middot; {s.timezone}
                      {#if s.end_at}
                        <div
                          class="text-[11px]"
                          style={selectedSchedule?.id === s.id ? 'color: var(--ink-secondary);' : 'color: var(--ink-muted);'}
                        >
                          until {formatTime(s.end_at)}
                        </div>
                      {/if}
                    </td>
                    <td class="px-4 py-2.5 mono-data text-[var(--ink-primary)]">
                      {formatTime(s.next_run_at)}
                    </td>
                    <td class="px-4 py-2.5 mono-data text-[var(--ink-primary)]">
                      {s.occurrences_sent}{s.occurrence_limit ? ` / ${s.occurrence_limit}` : ''}
                    </td>
                    <td class="px-4 py-2.5">
                      <span
                        class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                        style={statusBadgeStyle(s.status)}
                      >
                        {s.status}
                      </span>
                      {#if s.last_error}
                        <div
                          class="text-[11px] mono-data mt-1 max-w-[200px] truncate"
                          style="color: var(--danger-text);"
                          title={s.last_error}
                        >
                          {s.last_error}
                        </div>
                      {/if}
                    </td>
                    <td class="px-4 py-2.5 text-right whitespace-nowrap space-x-1">
                      <button
                        type="button"
                        onclick={() => void inspectSchedule(s.id)}
                        class="px-2 py-1 text-[11px] font-medium btn-secondary"
                      >
                        Inspect
                      </button>
                      {#if s.status === 'pending' || s.status === 'running'}
                        <button
                          type="button"
                          onclick={() => void scheduleAction(s.id, 'pause')}
                          class="px-2 py-1 text-[11px] font-medium btn-secondary"
                        >
                          Pause
                        </button>
                      {:else if s.status === 'paused'}
                        <button
                          type="button"
                          onclick={() => void scheduleAction(s.id, 'resume')}
                          class="px-2 py-1 text-[11px] font-semibold btn-primary"
                        >
                          Resume
                        </button>
                      {/if}
                      {#if s.status !== 'completed' && s.status !== 'cancelled'}
                        <button
                          type="button"
                          onclick={() => void scheduleAction(s.id, 'cancel')}
                          class="px-2 py-1 text-[11px] font-medium btn-danger"
                        >
                          Cancel
                        </button>
                      {/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </div>

      <!-- Right (38.2%): Schedule Detail Drawer -->
      <aside class="surface-card p-5 space-y-3">
        <div class="flex items-center justify-between gap-2">
          <h3 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Schedule Detail
          </h3>
          {#if selectedSchedule}
            <button
              type="button"
              onclick={() => (selectedSchedule = null)}
              class="p-1 text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
              aria-label="Close schedule detail"
            >
              <Icon name="x" class="w-4 h-4" />
            </button>
          {/if}
        </div>

        {#if scheduleDetailLoading && !selectedSchedule}
          <div class="text-xs text-[var(--ink-secondary)] py-6 text-center">
            Loading schedule detail...
          </div>
        {:else if selectedSchedule}
          <div class="text-xs mono-data text-[var(--ink-secondary)] truncate">
            ID: {selectedSchedule.id}
          </div>

          <div class="grid grid-cols-2 gap-2.5 text-xs">
            <div class="surface-inset p-2.5">
              <div class="text-[var(--ink-muted)]">Recipient</div>
              <div class="mono-data font-medium text-[var(--ink-primary)] mt-0.5 truncate">
                {selectedSchedule.recipient}
              </div>
            </div>
            <div class="surface-inset p-2.5">
              <div class="text-[var(--ink-muted)]">Status / Attempts</div>
              <div class="mono-data font-medium text-[var(--ink-primary)] mt-0.5">
                {selectedSchedule.status} ({selectedSchedule.attempts ?? 0})
              </div>
            </div>
            <div class="surface-inset p-2.5">
              <div class="text-[var(--ink-muted)]">Scheduled ({selectedSchedule.timezone})</div>
              <div class="mono-data font-medium text-[var(--ink-primary)] mt-0.5 truncate">
                {selectedSchedule.scheduled_at}
              </div>
            </div>
            <div class="surface-inset p-2.5">
              <div class="text-[var(--ink-muted)]">Pending Msg ID</div>
              <div class="mono-data font-medium text-[var(--ink-primary)] mt-0.5 truncate">
                {selectedSchedule.pending_message_id || '—'}
              </div>
            </div>
          </div>

          {#if selectedSchedule.last_error}
            <div
              class="p-3 rounded-md border text-xs mono-data whitespace-pre-wrap break-words"
              style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
            >
              <strong>Last Error:</strong> {selectedSchedule.last_error}
            </div>
          {/if}

          <div>
            <div class="text-xs font-semibold text-[var(--ink-primary)] mb-1.5">Stored Payload JSON</div>
            <pre
              class="surface-inset p-3 text-xs mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-words max-h-64"
            >{prettyJson(selectedSchedule.payload_json)}</pre>
          </div>
        {:else}
          <div class="surface-inset p-6 text-center text-xs text-[var(--ink-secondary)]">
            Select <strong class="text-[var(--ink-primary)]">Inspect</strong> on any scheduled send to view its metadata, attempts, and stored JSON payload.
          </div>
        {/if}
      </aside>
    </div>
  {/if}
</div>
