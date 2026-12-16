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

  let testUrl = $state('');
  let testSecret = $state('');
  let testing = $state(false);

  let inspectorTab = $state<'delivery' | 'ws'>('delivery');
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
        inspectorTab = 'delivery';
      }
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

<div class="space-y-5">
  <!-- View Header -->
  <div class="flex flex-wrap items-center justify-between gap-3">
    <div>
      <h1 class="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
        Webhook Telemetry &amp; Live Stream
      </h1>
      <p class="text-[13px] text-[var(--ink-secondary)] mt-0.5">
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
        <span class="mono-data">Prometheus /metrics</span>
        <Icon name="external" class="w-3.5 h-3.5 text-[var(--ink-secondary)]" />
      </a>
      <a
        href="/swagger-ui"
        target="_blank"
        rel="noopener noreferrer"
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <span class="mono-data">OpenAPI /swagger-ui</span>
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
    </div>
  </div>

  <!-- Compact Gateway Telemetry Strip -->
  <div
    class="surface-card grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-6 divide-y sm:divide-y-0 sm:divide-x divide-[var(--border-hairline)] overflow-hidden"
  >
    <div class="p-3.5">
      <div class="text-xs text-[var(--ink-secondary)]">Uptime</div>
      <div class="text-sm font-semibold mono-data text-[var(--ink-primary)] mt-0.5">
        {metrics ? formatDuration(metrics.uptime_secs) : '—'}
      </div>
    </div>
    <div class="p-3.5">
      <div class="text-xs text-[var(--ink-secondary)]">Fleet</div>
      <div class="text-sm font-semibold mono-data mt-0.5" style="color: var(--ok-text);">
        {metrics ? `${metrics.devices.connected}/${metrics.devices.total} Connected` : '—'}
      </div>
    </div>
    <div class="p-3.5">
      <div class="text-xs text-[var(--ink-secondary)]">Messages</div>
      <div class="text-xs font-semibold mono-data text-[var(--ink-primary)] mt-1">
        {metrics ? `${metrics.messages.sent} sent · ${metrics.messages.received} recv` : '—'}
      </div>
      {#if metrics && metrics.media_downloads_total !== undefined}
        <div class="text-[11px] mono-data text-[var(--ink-muted)] mt-0.5">
          {metrics.media_downloads_total} media downloads
        </div>
      {/if}
    </div>
    <div class="p-3.5">
      <div class="text-xs text-[var(--ink-secondary)]">Webhooks</div>
      <div class="text-xs font-semibold mono-data text-[var(--ink-primary)] mt-1">
        {#if metrics}
          <span style="color: var(--ok-text);">{metrics.webhooks.delivered} ok</span>
          &middot; {metrics.webhooks.pending} pend
          &middot; <span style="color: var(--danger-text);">{metrics.webhooks.failed} fail</span>
        {:else}
          —
        {/if}
      </div>
    </div>
    <div class="p-3.5">
      <div class="text-xs text-[var(--ink-secondary)]">Active Blasts</div>
      <div class="text-sm font-semibold mono-data text-[var(--ink-primary)] mt-0.5">
        {metrics ? `${metrics.blasts.active} (${metrics.blasts.queued} queued)` : '—'}
      </div>
    </div>
    <div class="p-3.5">
      <div class="text-xs text-[var(--ink-secondary)]">Memory RSS</div>
      <div class="text-sm font-semibold mono-data text-[var(--ink-primary)] mt-0.5">
        {metrics ? formatBytes(metrics.memory_bytes) : '—'}
      </div>
    </div>
  </div>

  <!-- Signed webhook.test Dispatcher -->
  <form onsubmit={handleTestWebhook} class="surface-card p-3.5 flex flex-wrap items-center gap-2.5">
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

    <button
      type="submit"
      disabled={testing}
      class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-semibold btn-primary shrink-0"
    >
      <Icon name="blast" class="w-3.5 h-3.5" />
      {testing ? 'Sending...' : 'Send Signed Test'}
    </button>
  </form>

  <!-- Split Workspace: Delivery Audit Table + Inspector / Live WS Stream -->
  <div class="grid grid-cols-1 lg:grid-cols-12 gap-5 items-start">
    <!-- Left: Delivery Audit Table -->
    <div class="lg:col-span-7 surface-card overflow-hidden">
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
                ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-700);'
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
        <div class="overflow-x-auto">
          <table class="w-full text-left text-xs">
            <thead style="background-color: var(--bg-inset); color: var(--ink-secondary);">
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
                  style={isSelected ? 'background-color: var(--pine-soft);' : ''}
                  class="hover:bg-[var(--bg-inset)]"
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
                      onclick={() => {
                        inspected = d;
                        inspectorTab = 'delivery';
                      }}
                      class="px-2 py-1 text-[11px] font-medium btn-secondary"
                    >
                      Inspect
                    </button>
                    <button
                      type="button"
                      onclick={() => void handleReplay(d.id)}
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
    </div>

    <!-- Right: Delivery Inspector / Live /ws Stream -->
    <div class="lg:col-span-5 surface-card overflow-hidden">
      <div
        class="px-4 py-2.5 border-b flex items-center justify-between gap-2"
        style="border-color: var(--border-hairline);"
      >
        <div class="flex items-center gap-3">
          <button
            type="button"
            onclick={() => (inspectorTab = 'delivery')}
            class="py-1 text-xs font-semibold transition-colors"
            style={inspectorTab === 'delivery'
              ? 'color: var(--pine-600); border-bottom: 2px solid var(--pine-600);'
              : 'color: var(--ink-secondary);'}
          >
            Delivery Inspector
          </button>
          <button
            type="button"
            onclick={() => (inspectorTab = 'ws')}
            class="py-1 text-xs font-semibold transition-colors tabular-nums"
            style={inspectorTab === 'ws'
              ? 'color: var(--pine-600); border-bottom: 2px solid var(--pine-600);'
              : 'color: var(--ink-secondary);'}
          >
            Live /ws Stream ({appStore.wsEvents.length})
          </button>
        </div>

        {#if inspectorTab === 'ws' && appStore.wsEvents.length > 0}
          <button
            type="button"
            onclick={() => appStore.clearWsEvents()}
            class="text-[11px] font-medium text-[var(--ink-secondary)] hover:text-[var(--ink-primary)]"
          >
            Clear
          </button>
        {/if}
      </div>

      {#if inspectorTab === 'delivery'}
        <div class="p-4 space-y-4">
          {#if !inspected}
            <div class="surface-inset p-8 text-center text-xs text-[var(--ink-secondary)]">
              Select a delivery row in the audit table to inspect payload and response details.
            </div>
          {:else}
            <div class="surface-inset p-3 text-xs space-y-1">
              <div class="flex items-center justify-between gap-2">
                <span class="font-semibold text-[var(--ink-primary)] mono-data">{inspected.event_type}</span>
                <span
                  class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                  style={deliveryStatusStyle(inspected.status)}
                >
                  {inspected.status}
                </span>
              </div>
              <div class="mono-data text-[11px] text-[var(--ink-secondary)] break-all">
                {inspected.target_url}
              </div>
              <div class="mono-data text-[11px] text-[var(--ink-muted)]">
                ID: {inspected.id}
              </div>
            </div>

            {#if inspected.last_error}
              <div
                class="p-3 rounded-md border text-xs mono-data overflow-x-auto whitespace-pre-wrap break-all"
                style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
              >
                <strong>Last Error:</strong> {inspected.last_error}
              </div>
            {/if}

            <div>
              <div class="text-xs font-semibold text-[var(--ink-primary)] mb-1.5">Delivery Payload</div>
              <pre
                class="surface-inset p-3 text-xs mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-all max-h-64"
              >{prettyJson(inspected.payload_json)}</pre>
            </div>

            <div>
              <div class="text-xs font-semibold text-[var(--ink-primary)] mb-1.5">
                Response Body (HTTP {inspected.http_status ?? 'N/A'})
              </div>
              <pre
                class="surface-inset p-3 text-xs mono-data text-[var(--ink-primary)] overflow-x-auto whitespace-pre-wrap break-all max-h-48"
              >{inspected.response_body || '(empty response body)'}</pre>
            </div>
          {/if}
        </div>
      {:else}
        <div class="p-4 space-y-3">
          <input
            type="text"
            bind:value={wsFilter}
            placeholder="Filter live /ws events by type, device, or payload..."
            class="w-full px-3 py-1.5 text-xs field-control"
          />

          <div class="surface-inset p-3 max-h-[460px] overflow-y-auto space-y-2">
            {#if filteredWsEvents.length === 0}
              <div class="py-8 text-center text-xs text-[var(--ink-secondary)]">
                Waiting for live gateway events on <span class="mono-data">/ws</span>...
              </div>
            {:else}
              {#each filteredWsEvents as ev, idx (`${ev.timestamp}-${ev.event}-${idx}`)}
                <div
                  class="pb-2 border-b text-xs space-y-1"
                  style="border-color: var(--border-hairline);"
                >
                  <div class="flex items-center justify-between gap-2 mono-data">
                    <span class="font-semibold" style="color: var(--pine-700);">{ev.event}</span>
                    <span class="text-[11px] text-[var(--ink-muted)]">
                      {ev.device_id} &middot; {formatTimestampMs(ev.timestamp)}
                    </span>
                  </div>
                  <pre class="text-[11px] mono-data text-[var(--ink-secondary)] overflow-x-auto whitespace-pre-wrap break-all">{JSON.stringify(ev.payload)}</pre>
                </div>
              {/each}
            {/if}
          </div>
        </div>
      {/if}
    </div>
  </div>
</div>
