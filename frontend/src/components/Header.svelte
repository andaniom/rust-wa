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
  class="h-14 shrink-0 sticky top-0 z-20 px-3 sm:px-4 lg:px-7 flex items-center justify-between gap-2 sm:gap-3 border-b"
  style="background-color: var(--bg-chrome); border-color: var(--border-hairline);"
>
  <div class="flex items-center gap-2 sm:gap-2.5 min-w-0 flex-1 lg:flex-initial">
    <!-- Mobile navigation toggle -->
    <button
      type="button"
      onclick={() => appStore.setMobileNavOpen(true)}
      class="lg:hidden w-9 h-9 shrink-0 flex items-center justify-center rounded-md border text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
      style="background-color: var(--bg-surface); border-color: var(--border-strong);"
      aria-label="Open navigation menu"
    >
      <Icon name="menu" class="w-4 h-4" />
    </button>

    <!-- Active Slot Switcher -->
    <div
      class="focus-ring-within flex items-center gap-2 px-2 sm:px-2.5 min-h-9 lg:min-h-0 lg:py-1.5 rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] min-w-0 flex-1 sm:flex-initial transition-colors"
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
        class="bg-transparent text-xs font-semibold text-[var(--ink-primary)] focus:outline-none pr-5 w-full sm:w-auto sm:max-w-[260px] truncate cursor-pointer"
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

    <!-- Compact Fleet Summary -->
    <div
      class="hidden md:inline-flex items-center gap-2 px-2.5 py-1.5 rounded-md border text-xs tabular-nums"
      style="background-color: var(--bg-surface); border-color: var(--border-hairline); color: var(--ink-secondary);"
    >
      <span>
        <span class="mono-data font-semibold" style="color: var(--ok-text);">{connectedDevices}</span>/<span class="mono-data font-semibold text-[var(--ink-primary)]">{totalDevices}</span> online
      </span>
      {#if pendingDevices > 0}
        <span class="text-[var(--border-strong)]" aria-hidden="true">·</span>
        <span>
          <span class="mono-data font-semibold" style="color: var(--warn-text);">{pendingDevices}</span> pending
        </span>
      {/if}
    </div>
  </div>

  <!-- Live /ws Stream & Gateway Controls -->
  <div class="flex items-center gap-1.5 sm:gap-2 shrink-0">
    <div class="flex items-center">
      <button
        type="button"
        onclick={() => appStore.setTab('webhooks')}
        title="Open live /ws stream console"
        class="inline-flex items-center gap-1.5 px-2 sm:px-2.5 min-h-9 lg:min-h-0 lg:py-1.5 rounded-l-md text-xs font-medium border border-r-0 transition-colors tabular-nums"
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
          class={`w-2 h-2 rounded-full shrink-0 ${appStore.wsState === 'connecting' ? 'animate-pulse' : ''}`}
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
            ? '/ws'
            : appStore.wsState === 'connecting'
              ? '/ws…'
              : '/ws off'}
        </span>
        <span class="hidden sm:inline opacity-80 mono-data">
          · {appStore.wsEvents.length}
        </span>
      </button>
      <button
        type="button"
        onclick={() => appStore.reconnectWs()}
        title="Reconnect WebSocket stream"
        aria-label="Reconnect WebSocket stream"
        class="w-9 h-9 lg:w-auto lg:h-auto lg:p-1.5 flex items-center justify-center rounded-r-md border text-xs font-medium text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
        style="background-color: var(--bg-surface); border-color: var(--border-strong);"
      >
        <Icon name="refresh" class="w-3.5 h-3.5" />
      </button>
    </div>

    <a
      href="/metrics"
      target="_blank"
      rel="noopener noreferrer"
      class="hidden sm:inline-flex items-center gap-1 px-2.5 min-h-9 lg:min-h-0 lg:py-1.5 rounded-md border text-xs font-medium hover:bg-[var(--bg-hover)] transition-colors"
      style="background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);"
      title="Prometheus /metrics"
    >
      <span class="mono-data">/metrics</span>
      <Icon name="external" class="w-3 h-3 text-[var(--ink-secondary)]" />
    </a>

    <button
      type="button"
      onclick={() => appStore.toggleTheme()}
      title={appStore.theme === 'dark' ? 'Switch to light mode' : 'Switch to dark mode'}
      aria-label={appStore.theme === 'dark' ? 'Switch to light mode' : 'Switch to dark mode'}
      class="w-9 h-9 lg:w-auto lg:h-auto lg:p-1.5 flex items-center justify-center rounded-md border text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
      style="background-color: var(--bg-surface); border-color: var(--border-strong);"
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
      class="w-9 h-9 lg:w-auto lg:h-auto lg:p-1.5 flex items-center justify-center rounded-md border text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors"
      style="background-color: var(--bg-surface); border-color: var(--border-strong);"
    >
      <Icon name="refresh" class={`w-4 h-4 ${appStore.devicesLoading ? 'animate-spin' : ''}`} />
    </button>
  </div>
</header>
