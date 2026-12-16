<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import {
    formatBytes,
    formatDateTimeMs,
    formatDuration,
    formatTimestampMs,
  } from '../lib/format';
  import type { AppMetrics, WebhookDelivery } from '../lib/types';

  let metrics = $state<AppMetrics | null>(null);
  let metricsLoading = $state(false);

  let deliveries = $state<WebhookDelivery[]>([]);
  let deliveriesLoading = $state(false);
  let statusFilter = $state('');
  let scopeToDevice = $state(false);

  let showTestPanel = $state(false);
  let testUrl = $state('');
  let testSecret = $state('');
  let testing = $state(false);

  let inspected = $state<WebhookDelivery | null>(null);
  let wsFilter = $state('');

  let filteredWsEvents = $derived.by(() => {
    const q = wsFilter.trim().toLowerCase();
    if (!q) return appStore.wsEvents;
    return appStore.wsEvents.filter(
      (ev) =>
        ev.event.toLowerCase().includes(q) ||
        ev.device_id.toLowerCase().includes(q) ||
        JSON.stringify(ev.payload).toLowerCase().includes(q),
    );
  });

  async function loadMetrics() {
    metricsLoading = true;
    try {
      metrics = await api.getAppMetrics();
    } catch (err) {
      appStore.notifyError('Failed to load metrics', err instanceof Error ? err.message : String(err));
    } finally {
      metricsLoading = false;
    }
  }

  async function loadDeliveries() {
    deliveriesLoading = true;
    try {
      const res = await api.listWebhookDeliveries({
        device_id: scopeToDevice && appStore.activeDeviceId ? appStore.activeDeviceId : undefined,
        status: statusFilter || undefined,
        limit: 50,
      });
      deliveries = res.data;
      if (inspected) {
        const updated = res.data.find((d) => d.id === inspected?.id);
        if (updated) inspected = updated;
      } else if (res.data.length > 0) {
        inspected = res.data[0];
      }
    } catch (err) {
      appStore.notifyError(
        'Failed to load webhook deliveries',
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      deliveriesLoading = false;
    }
  }

  async function handleTestWebhook(e: SubmitEvent) {
    e.preventDefault();
    testing = true;
    try {
      const record = await api.testWebhook(appStore.activeDeviceId, {
        url: testUrl.trim() || undefined,
        secret: testSecret.trim() || undefined,
      });
      appStore.notifySuccess('Signed webhook.test queued');
      if (record && record.id) {
        inspected = record;
      }
      showTestPanel = false;
      await loadDeliveries();
      await loadMetrics();
    } catch (err) {
      appStore.notifyError('Test webhook failed', err instanceof Error ? err.message : String(err));
    } finally {
      testing = false;
    }
  }

  async function handleReplay(id: string) {
    try {
      const updated = await api.replayWebhookDelivery(id);
      appStore.notifySuccess('Delivery re-queued for replay', id);
      if (updated && updated.id) {
        inspected = updated;
      }
      await loadDeliveries();
      await loadMetrics();
    } catch (err) {
      appStore.notifyError('Replay failed', err instanceof Error ? err.message : String(err));
    }
  }

  function prettyJson(raw: string): string {
    try {
      return JSON.stringify(JSON.parse(raw), null, 2);
    } catch {
      return raw;
    }
  }

  function deliveryStatusStyle(status: string): string {
    if (status === 'delivered') {
      return 'background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);';
    }
    if (status === 'pending') {
      return 'background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);';
    }
    return 'background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);';
  }

  let metricsMounted = false;
  let lastDeliveryQueryKey = '';

  $effect(() => {
    if (!metricsMounted) {
      metricsMounted = true;
      void loadMetrics();
    }
  });

  $effect(() => {
    const devScope = scopeToDevice && appStore.activeDeviceId ? appStore.activeDeviceId : '';
    const key = `${devScope}|${statusFilter}`;
    if (key !== lastDeliveryQueryKey) {
      lastDeliveryQueryKey = key;
      void loadDeliveries();
    }
  });
</script>

<div class="page-shell">
  <!-- Clean Page Header + Send Test Webhook CTA -->
  <header class="page-header">
    <div>
      <h1>Webhook Telemetry &amp; Live Stream</h1>
      <p>
        Audit dual-HMAC signed deliveries, replay failed dispatches, and monitor the live <span class="mono-data">/ws</span> stream.
      </p>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <a
        href="/metrics"
        target="_blank"
        rel="noopener noreferrer"
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <span class="mono-data">/metrics</span>
        <Icon name="external" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
      </a>
      <a
        href="/swagger-ui"
        target="_blank"
        rel="noopener noreferrer"
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <span class="mono-data">/swagger-ui</span>
        <Icon name="external" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
      </a>
      <button
        type="button"
        onclick={() => {
          void loadMetrics();
          void loadDeliveries();
        }}
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <Icon name="refresh" class={`w-3.5 h-3.5 ${metricsLoading || deliveriesLoading ? 'animate-spin' : ''}`} />
        Refresh
      </button>
      <button
        type="button"
        onclick={() => (showTestPanel = !showTestPanel)}
        class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-semibold btn-primary"
      >
        <Icon name="blast" class="w-3.5 h-3.5" />
        Send Test Webhook
      </button>
    </div>
  </header>

  <!-- Collapsible Signed Test Dispatcher -->
  {#if showTestPanel}
    <form onsubmit={handleTestWebhook} class="surface-card p-4 flex flex-wrap items-center gap-2.5">
      <span
        class="px-2.5 py-1.5 rounded-md border text-xs mono-data text-[var(--ink-primary)] shrink-0"
        style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
      >
        POST /webhooks/test
      </span>

      <label for="test-wh-url" class="sr-only">Override Webhook URL</label>
      <input
        id="test-wh-url"
        type="url"
        bind:value={testUrl}
        placeholder="Override target URL (uses device/global URL if blank)"
        class="flex-1 min-w-[220px] px-3 py-1.5 text-xs mono-data field-control"
      />

      <label for="test-wh-sec" class="sr-only">Override HMAC Secret</label>
      <input
        id="test-wh-sec"
        type="password"
        bind:value={testSecret}
        placeholder="Optional HMAC secret"
        class="w-full sm:w-52 px-3 py-1.5 text-xs field-control"
      />

      <div class="flex items-center gap-2 shrink-0">
        <button
          type="button"
          onclick={() => (showTestPanel = false)}
          class="px-3 py-1.5 text-xs font-medium btn-secondary"
        >
          Cancel
        </button>
        <button
          type="submit"
          disabled={testing}
          class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-semibold btn-primary"
        >
          <Icon name="send" class="w-3.5 h-3.5" />
          {testing ? 'Sending...' : 'Dispatch Test'}
        </button>
      </div>
    </form>
  {/if}

  <!-- Compact 4-Metric Telemetry Strip -->
  <section
    aria-label="Gateway telemetry"
    class="surface-card grid grid-cols-2 lg:grid-cols-4 gap-px overflow-hidden"
    style="background-color: var(--border-hairline);"
  >
    <div class="p-3.5" style="background-color: var(--bg-surface);">
      <div class="text-xs text-[var(--ink-secondary)]">Fleet &amp; Uptime</div>
      <div class="text-sm font-semibold mono-data mt-0.5" style="color: var(--ok-text);">
        {metrics ? `${metrics.devices.connected}/${metrics.devices.total} Connected` : '—'}
      </div>
      {#if metrics}
        <div class="text-[11px] mono-data text-[var(--ink-muted)] mt-0.5">
          Up {formatDuration(metrics.uptime_secs)}
        </div>
      {/if}
    </div>

    <div class="p-3.5" style="background-color: var(--bg-surface);">
      <div class="text-xs text-[var(--ink-secondary)]">Webhook Deliveries</div>
      <div class="text-sm font-semibold mono-data text-[var(--ink-primary)] mt-0.5">
        {#if metrics}
          <span style="color: var(--ok-text);">{metrics.webhooks.delivered} ok</span>
          &middot; {metrics.webhooks.pending} pend
          &middot; <span style="color: var(--danger-text);">{metrics.webhooks.failed} fail</span>
        {:else}
          —
        {/if}
      </div>
    </div>

    <div class="p-3.5" style="background-color: var(--bg-surface);">
      <div class="text-xs text-[var(--ink-secondary)]">Messages</div>
      <div class="text-sm font-semibold mono-data text-[var(--ink-primary)] mt-0.5">
        {metrics ? `${metrics.messages.sent} sent · ${metrics.messages.received} recv` : '—'}
      </div>
      {#if metrics && metrics.media_downloads_total !== undefined}
        <div class="text-[11px] mono-data text-[var(--ink-muted)] mt-0.5">
          {metrics.media_downloads_total} media downloads
        </div>
      {/if}
    </div>

    <div class="p-3.5" style="background-color: var(--bg-surface);">
      <div class="text-xs text-[var(--ink-secondary)]">Blasts &amp; Memory</div>
      <div class="text-sm font-semibold mono-data text-[var(--ink-primary)] mt-0.5">
        {metrics ? `${metrics.blasts.active} active (${metrics.blasts.queued} queued)` : '—'}
      </div>
      {#if metrics}
        <div class="text-[11px] mono-data text-[var(--ink-muted)] mt-0.5">
          RSS {formatBytes(metrics.memory_bytes)}
        </div>
      {/if}
    </div>
  </section>

  <!-- Golden Split Reverse: 61.8% Delivery Audit & Inspector | 38.2% Live /ws Stream -->
  <div class="golden-split-reverse">
    <!-- Left 61.8%: Delivery Audit Table + Payload/Response Inspector -->
    <div class="space-y-4 min-w-0">
      <section class="surface-card overflow-hidden" aria-label="Webhook delivery audit">
        <div
          class="px-4 py-3 border-b flex flex-wrap items-center justify-between gap-2.5"
          style="border-color: var(--border-hairline);"
        >
          <div class="flex items-center gap-2">
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">Delivery Audit</h2>
            {#if appStore.activeDeviceId}
              <button
                type="button"
                onclick={() => {
                  scopeToDevice = !scopeToDevice;
                }}
                class="px-2 py-0.5 rounded-md border text-xs font-medium"
                style={scopeToDevice
                  ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-ink);'
                  : 'background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);'}
              >
                {scopeToDevice ? appStore.activeDeviceId : 'All Devices'}
              </button>
            {/if}
          </div>

          <div
            class="inline-flex p-0.5 rounded-md border"
            style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
          >
            {#each [
              { value: '', label: 'All' },
              { value: 'delivered', label: 'Delivered' },
              { value: 'pending', label: 'Pending' },
              { value: 'failed', label: 'Failed' },
            ] as opt (opt.value)}
              <button
                type="button"
                onclick={() => {
                  statusFilter = opt.value;
                }}
                class="px-2.5 py-1 rounded text-xs font-medium transition-colors"
                style={statusFilter === opt.value
                  ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                  : 'color: var(--ink-secondary); border: 1px solid transparent;'}
              >
                {opt.label}
              </button>
            {/each}
          </div>
        </div>

        {#if deliveries.length === 0}
          <div class="p-10 text-center text-xs text-[var(--ink-secondary)]">
            {deliveriesLoading ? 'Loading delivery audit...' : 'No webhook deliveries recorded yet.'}
          </div>
        {:else}
          <div class="overflow-x-auto max-h-[340px] overflow-y-auto">
            <table class="w-full text-left text-xs">
              <thead class="sticky top-0 z-10" style="background-color: var(--bg-inset); color: var(--ink-secondary);">
                <tr>
                  <th class="px-3.5 py-2.5 font-semibold whitespace-nowrap">Timestamp</th>
                  <th class="px-3.5 py-2.5 font-semibold whitespace-nowrap">Device</th>
                  <th class="px-3.5 py-2.5 font-semibold whitespace-nowrap">Event</th>
                  <th class="px-3.5 py-2.5 font-semibold whitespace-nowrap">HTTP / Status</th>
                  <th class="px-3.5 py-2.5 font-semibold whitespace-nowrap">Attempts</th>
                  <th class="px-3.5 py-2.5 font-semibold text-right whitespace-nowrap">Actions</th>
                </tr>
              </thead>
              <tbody class="divide-y divide-[var(--border-hairline)]">
                {#each deliveries as d (d.id)}
                  {@const isSelected = inspected?.id === d.id}
                  <tr
                    onclick={() => (inspected = d)}
                    style={isSelected ? 'background-color: var(--pine-soft);' : ''}
                    class="hover:bg-[var(--bg-hover)] cursor-pointer transition-colors"
                  >
                    <td class="px-3.5 py-2.5 mono-data text-[var(--ink-secondary)] whitespace-nowrap">
                      {formatDateTimeMs(d.created_at)}
                    </td>
                    <td class="px-3.5 py-2.5 mono-data text-[var(--ink-primary)] whitespace-nowrap">
                      {d.device_id || 'global'}
                    </td>
                    <td class="px-3.5 py-2.5 mono-data font-medium text-[var(--ink-primary)] whitespace-nowrap">
                      {d.event_type}
                    </td>
                    <td class="px-3.5 py-2.5 whitespace-nowrap">
                      <span
                        class="px-2 py-0.5 rounded-full text-[11px] font-semibold border mono-data"
                        style={deliveryStatusStyle(d.status)}
                      >
                        {d.http_status ?? d.status}
                      </span>
                    </td>
                    <td class="px-3.5 py-2.5 mono-data text-[var(--ink-secondary)] whitespace-nowrap">
                      {d.attempts}/{d.max_attempts}
                    </td>
                    <td class="px-3.5 py-2.5 text-right whitespace-nowrap space-x-1.5">
                      <button
                        type="button"
                        onclick={(e) => {
                          e.stopPropagation();
                          inspected = d;
                        }}
                        class="px-2 py-1 text-[11px] font-medium btn-secondary"
                      >
                        Inspect
                      </button>
                      <button
                        type="button"
                        onclick={(e) => {
                          e.stopPropagation();
                          void handleReplay(d.id);
                        }}
                        class="px-2 py-1 text-[11px] font-medium btn-secondary inline-flex items-center gap-1"
                      >
                        <Icon name="replay" class="w-3 h-3" />
                        Replay
                      </button>
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/if}
      </section>

      <!-- Payload & Response Inspector -->
      <section class="surface-card overflow-hidden" aria-label="Payload and response inspector">
        <div
          class="px-4 py-3 border-b flex items-center justify-between gap-2"
          style="border-color: var(--border-hairline);"
        >
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Payload &amp; Response Inspector
          </h2>
          {#if inspected}
            <span
              class="px-2 py-0.5 rounded-full text-[11px] font-semibold border mono-data"
              style={deliveryStatusStyle(inspected.status)}
            >
              {inspected.status}
            </span>
          {/if}
        </div>

        <div class="p-4 space-y-4">
          {#if !inspected}
            <div class="surface-inset p-8 text-center text-xs text-[var(--ink-secondary)]">
              Select a delivery row above to inspect its signed payload and HTTP response.
            </div>
          {:else}
            <div class="surface-inset p-3 text-xs space-y-1">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <span class="font-semibold text-[var(--ink-primary)] mono-data">{inspected.event_type}</span>
                <span class="mono-data text-[11px] text-[var(--ink-muted)]">
                  ID: {inspected.id}
                </span>
              </div>
              <div class="mono-data text-[11px] text-[var(--ink-secondary)] break-all">
                {inspected.target_url}
              </div>
            </div>

            {#if inspected.last_error}
              <div
                class="p-3 rounded-md border text-xs mono-data overflow-x-auto whitespace-pre-wrap break-words"
                style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
              >
                <strong>Last Error:</strong> {inspected.last_error}
              </div>
            {/if}

            <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
              <div class="min-w-0">
                <div class="text-xs font-semibold text-[var(--ink-primary)] mb-1.5">Delivery Payload</div>
                <pre
                  class="surface-inset p-3 text-xs mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-words max-h-60"
                >{prettyJson(inspected.payload_json)}</pre>
              </div>

              <div class="min-w-0">
                <div class="text-xs font-semibold text-[var(--ink-primary)] mb-1.5">
                  Response Body (HTTP {inspected.http_status ?? 'N/A'})
                </div>
                <pre
                  class="surface-inset p-3 text-xs mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-words max-h-60"
                >{inspected.response_body || '(empty response body)'}</pre>
              </div>
            </div>
          {/if}
        </div>
      </section>
    </div>

    <!-- Right 38.2%: Live /ws Event Stream Console -->
    <section class="surface-card overflow-hidden flex flex-col" aria-label="Live WebSocket event stream">
      <div
        class="px-4 py-3 border-b flex items-center justify-between gap-2"
        style="border-color: var(--border-hairline);"
      >
        <div class="flex items-center gap-2">
          <Icon name="radio" class="w-4 h-4 text-[var(--pine-ink)]" />
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)] tabular-nums">
            Live <span class="mono-data">/ws</span> Stream ({appStore.wsEvents.length})
          </h2>
        </div>

        {#if appStore.wsEvents.length > 0}
          <button
            type="button"
            onclick={() => appStore.clearWsEvents()}
            class="px-2 py-0.5 text-[11px] font-medium btn-secondary"
          >
            Clear
          </button>
        {/if}
      </div>

      <div class="p-3.5 space-y-3 flex-1 flex flex-col">
        <div class="relative">
          <Icon name="search" class="w-3.5 h-3.5 text-[var(--ink-muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
          <input
            type="text"
            bind:value={wsFilter}
            placeholder="Filter /ws events by type, device, or payload..."
            aria-label="Filter live WebSocket events"
            class="w-full pl-8 pr-3 py-1.5 text-xs field-control"
          />
        </div>

        <div class="surface-inset p-3 flex-1 min-h-[360px] max-h-[620px] overflow-y-auto space-y-2.5">
          {#if filteredWsEvents.length === 0}
            <div class="py-12 text-center text-xs text-[var(--ink-secondary)]">
              Waiting for live gateway events on <span class="mono-data">/ws</span>...
            </div>
          {:else}
            {#each filteredWsEvents as ev, idx (`${ev.timestamp}-${ev.event}-${idx}`)}
              <div
                class="pb-2.5 border-b text-xs space-y-1"
                style="border-color: var(--border-hairline);"
              >
                <div class="flex items-center justify-between gap-2 mono-data">
                  <span class="font-semibold" style="color: var(--pine-ink);">{ev.event}</span>
                  <span class="text-[11px] text-[var(--ink-muted)] tabular-nums">
                    {ev.device_id} &middot; {formatTimestampMs(ev.timestamp)}
                  </span>
                </div>
                <pre class="text-[11px] mono-data text-[var(--ink-secondary)] overflow-x-auto whitespace-pre-wrap break-words">{JSON.stringify(ev.payload)}</pre>
              </div>
            {/each}
          {/if}
        </div>
      </div>
    </section>
  </div>
</div>
