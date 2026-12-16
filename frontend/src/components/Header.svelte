<script lang="ts">
  import Icon from './Icon.svelte';
  import { appStore } from '../lib/store.svelte';

  let totalDevices = $derived(appStore.devices.length);
  let connectedDevices = $derived(
    appStore.devices.filter((d) => d.is_connected && d.is_logged_in).length,
  );
  let pendingDevices = $derived(
    appStore.devices.filter((d) => !d.is_logged_in).length,
  );
</script>

<header
  class="h-14 shrink-0 sticky top-0 z-20 px-4 lg:px-6 flex items-center justify-between gap-3 border-b"
  style="background-color: var(--bg-chrome); border-color: var(--border-hairline);"
>
  <div class="flex items-center gap-2.5 min-w-0">
    <!-- Mobile navigation toggle -->
    <button
      type="button"
      onclick={() => appStore.setMobileNavOpen(true)}
      class="lg:hidden p-1.5 rounded-md border text-[var(--ink-primary)] hover:bg-[var(--bg-hover)]"
      style="background-color: var(--bg-surface); border-color: var(--border-strong);"
      aria-label="Open navigation menu"
    >
      <Icon name="menu" class="w-4 h-4" />
    </button>

    <!-- Active Slot Switcher -->
    <div
      class="flex items-center gap-2 px-2.5 py-1 rounded-md border min-w-0"
      style="background-color: var(--bg-surface); border-color: var(--border-strong);"
    >
      <span
        class="w-2 h-2 rounded-full shrink-0"
        style={`background-color: ${
          appStore.activeDevice?.is_connected && appStore.activeDevice?.is_logged_in
            ? 'var(--ok-text)'
            : appStore.activeDevice?.is_connected
              ? 'var(--warn-text)'
              : 'var(--ink-muted)'
        };`}
      ></span>

      <label for="active-device-select" class="sr-only">Active WhatsApp device slot</label>
      <select
        id="active-device-select"
        value={appStore.activeDeviceId ?? ''}
        onchange={(e) => {
          const val = (e.currentTarget as HTMLSelectElement).value;
          appStore.selectDevice(val || null);
        }}
        class="bg-transparent text-xs font-semibold text-[var(--ink-primary)] focus:outline-none pr-1 max-w-[180px] sm:max-w-[260px] truncate cursor-pointer"
      >
        {#if appStore.devices.length === 0}
          <option value="">No device slots</option>
        {:else}
          {#each appStore.devices as dev (dev.device_id)}
            <option value={dev.device_id}>
              {dev.device_id}{dev.jid ? ` · ${dev.jid}` : ' · Unpaired'}
            </option>
          {/each}
        {/if}
      </select>

      {#if appStore.activeDevice?.sender_ref}
        <span
          class="hidden xl:inline-flex items-center px-1.5 py-0.5 rounded text-[11px] mono-data border"
          style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
          title={`Sender Ref: ${appStore.activeDevice.sender_ref}`}
        >
          {appStore.activeDevice.sender_ref.slice(0, 10)}
        </span>
      {/if}
    </div>

    <!-- Fleet Health Summary Pills -->
    <div class="hidden md:flex items-center gap-1.5 text-xs tabular-nums">
      <span
        class="px-2 py-1 rounded-md border font-medium"
        style="background-color: var(--bg-surface); border-color: var(--border-hairline); color: var(--ink-secondary);"
      >
        <span class="mono-data font-semibold text-[var(--ink-primary)]">{totalDevices}</span> Total
      </span>
      <span
        class="px-2 py-1 rounded-md border font-medium"
        style="background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);"
      >
        <span class="mono-data font-semibold">{connectedDevices}</span> Connected
      </span>
      {#if pendingDevices > 0}
        <span
          class="px-2 py-1 rounded-md border font-medium"
          style="background-color: var(--bg-surface); border-color: var(--border-hairline); color: var(--ink-secondary);"
        >
          <span class="mono-data font-semibold">{pendingDevices}</span> Pending Pair
        </span>
      {/if}
    </div>
  </div>

  <!-- Live /ws Stream Pill & Gateway Utilities -->
  <div class="flex items-center gap-2 shrink-0">
    <div class="flex items-center">
      <button
        type="button"
        onclick={() => appStore.setTab('webhooks')}
        title="Open live /ws stream console"
        class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-l-md text-xs font-medium border border-r-0 transition-colors tabular-nums"
        style={`background-color: ${
          appStore.wsState === 'connected'
            ? 'var(--ok-bg)'
            : appStore.wsState === 'connecting'
              ? 'var(--warn-bg)'
              : 'var(--danger-bg)'
        }; border-color: ${
          appStore.wsState === 'connected'
            ? 'var(--ok-border)'
            : appStore.wsState === 'connecting'
              ? 'var(--warn-border)'
              : 'var(--danger-border)'
        }; color: ${
          appStore.wsState === 'connected'
            ? 'var(--ok-text)'
            : appStore.wsState === 'connecting'
              ? 'var(--warn-text)'
              : 'var(--danger-text)'
        };`}
      >
        <span
          class={`w-2 h-2 rounded-full ${appStore.wsState === 'connecting' ? 'animate-pulse' : ''}`}
          style={`background-color: ${
            appStore.wsState === 'connected'
              ? 'var(--ok-text)'
              : appStore.wsState === 'connecting'
                ? 'var(--warn-text)'
                : 'var(--danger-text)'
          };`}
        ></span>
        <span class="mono-data">
          {appStore.wsState === 'connected'
            ? '/ws Connected'
            : appStore.wsState === 'connecting'
              ? '/ws Connecting'
              : '/ws Offline'}
        </span>
        <span class="hidden sm:inline opacity-80 mono-data">
          · {appStore.wsEvents.length} events
        </span>
      </button>
      <button
        type="button"
        onclick={() => appStore.reconnectWs()}
        title="Reconnect WebSocket stream"
        aria-label="Reconnect WebSocket stream"
        class="px-2 py-1 rounded-r-md border text-xs font-medium hover:bg-[var(--bg-hover)]"
        style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-secondary);"
      >
        <Icon name="refresh" class="w-3.5 h-3.5" />
      </button>
    </div>

    <div class="hidden sm:flex items-center gap-1.5">
      <a
        href="/swagger-ui"
        target="_blank"
        rel="noopener noreferrer"
        class="inline-flex items-center gap-1 px-2.5 py-1 rounded-md border text-xs font-medium hover:bg-[var(--bg-hover)]"
        style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);"
        title="OpenAPI 3.1 / Swagger UI"
      >
        <span>Swagger</span>
        <Icon name="external" class="w-3 h-3 text-[var(--ink-secondary)]" />
      </a>
      <a
        href="/metrics"
        target="_blank"
        rel="noopener noreferrer"
        class="inline-flex items-center gap-1 px-2.5 py-1 rounded-md border text-xs font-medium hover:bg-[var(--bg-hover)]"
        style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);"
        title="Prometheus /metrics"
      >
        <span class="mono-data">/metrics</span>
        <Icon name="external" class="w-3 h-3 text-[var(--ink-secondary)]" />
      </a>
    </div>

    <button
      type="button"
      onclick={() => appStore.toggleTheme()}
      title={appStore.theme === 'dark' ? 'Switch to light mode' : 'Switch to dark mode'}
      aria-label={appStore.theme === 'dark' ? 'Switch to light mode' : 'Switch to dark mode'}
      class="p-1.5 rounded-md border hover:bg-[var(--bg-hover)] transition-colors"
      style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-secondary);"
    >
      <Icon name={appStore.theme === 'dark' ? 'sun' : 'moon'} class="w-4 h-4" />
    </button>

    <button
      type="button"
      onclick={() => {
        void appStore.loadAppInfo();
        void appStore.loadDevices();
      }}
      title={appStore.healthInfo ? `Refresh fleet & health (${appStore.healthInfo.status})` : 'Refresh fleet status'}
      aria-label="Refresh fleet status"
      class="p-1.5 rounded-md border hover:bg-[var(--bg-hover)]"
      style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-secondary);"
    >
      <Icon name="refresh" class={`w-4 h-4 ${appStore.devicesLoading ? 'animate-spin' : ''}`} />
    </button>
  </div>
</header>
