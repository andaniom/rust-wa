<script lang="ts">
  import QRCode from 'qrcode';
  import Icon from '../components/Icon.svelte';
  import CreateDeviceModal from '../components/CreateDeviceModal.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import { copyToClipboard } from '../lib/format';
  import type { DeviceInfo, DeviceStatus, QrLoginResult } from '../lib/types';

  type InspectorTab = 'pairing' | 'webhook' | 'profile';

  let showCreate = $state(false);
  let busyId = $state<string | null>(null);
  let confirmDeleteId = $state<string | null>(null);

  // Unified inspector target & tab
  let inspectedDeviceId = $state<string | null>(null);
  let activeTab = $state<InspectorTab>('pairing');

  // Pairing state
  let pairMode = $state<'qr' | 'code'>('qr');
  let qrResult = $state<QrLoginResult | null>(null);
  let renderedQrDataUrl = $state('');
  let qrLoading = $state(false);
  let qrError = $state('');
  let countdown = $state(0);

  let pairPhone = $state('');
  let pairCode = $state('');
  let pairLoading = $state(false);
  let pairError = $state('');

  // Account profile & live status inspection
  let liveDiag = $state<DeviceStatus | null>(null);
  let liveDiagLoading = $state(false);
  let profilePushName = $state('');
  let profileSaving = $state(false);
  let avatarFile = $state<File | null>(null);
  let avatarInputEl = $state<HTMLInputElement | null>(null);
  let avatarSaving = $state(false);

  // Webhook state
  let whLoading = $state(false);
  let whSaving = $state(false);
  let whTesting = $state(false);
  let whError = $state('');
  let whUrl = $state('');
  let whSecret = $state('');
  let whSecretSet = $state(false);
  let whEventsList = $state<string[]>([]);
  let whCustomEvents = $state('');
  let whHeaders = $state<Array<{ key: string; value: string }>>([{ key: '', value: '' }]);
  let whHeaderNames = $state<string[]>([]);
  let whClearHeaders = $state(false);
  let whVerifyTls = $state(true);

  let lastQrFetchedId = '';
  let lastWebhookLoadedId = '';

  const commonEvents = ['message', 'message.ack', 'group.participants', 'device.paired'];

  let inspectedDevice = $derived.by(() => {
    if (inspectedDeviceId) {
      const found = appStore.devices.find((d) => d.device_id === inspectedDeviceId);
      if (found) return found;
    }
    return appStore.activeDevice ?? appStore.devices[0] ?? null;
  });

  let qrSrc = $derived.by(() => {
    if (qrResult?.qr_image_base64) {
      return qrResult.qr_image_base64.startsWith('data:')
        ? qrResult.qr_image_base64
        : `data:image/png;base64,${qrResult.qr_image_base64}`;
    }
    return renderedQrDataUrl;
  });

  async function renderQrFallback(qrString: string) {
    if (!qrString) {
      renderedQrDataUrl = '';
      return;
    }
    try {
      renderedQrDataUrl = await QRCode.toDataURL(qrString, {
        width: 220,
        margin: 2,
        color: { dark: '#161A18', light: '#FFFFFF' },
      });
    } catch {
      renderedQrDataUrl = '';
    }
  }

  async function fetchQr(devId: string) {
    qrLoading = true;
    qrError = '';
    try {
      const res = await api.loginQr(devId);
      qrResult = res;
      countdown = res.qr_duration ?? res.expires_in_secs ?? 30;
      if (!res.qr_image_base64 && res.qr_code) {
        await renderQrFallback(res.qr_code);
      } else {
        renderedQrDataUrl = '';
      }
    } catch (err) {
      qrError = err instanceof Error ? err.message : String(err);
    } finally {
      qrLoading = false;
    }
  }

  async function requestPairCode(e: SubmitEvent) {
    e.preventDefault();
    const dev = inspectedDevice;
    if (!dev || !pairPhone.trim()) return;
    pairLoading = true;
    pairError = '';
    pairCode = '';
    try {
      const res = await api.loginCode(dev.device_id, pairPhone.trim());
      pairCode = res.pair_code;
      appStore.notifyInfo('Pairing code generated', `Enter ${res.pair_code} on your phone`);
    } catch (err) {
      pairError = err instanceof Error ? err.message : String(err);
    } finally {
      pairLoading = false;
    }
  }

  function formatPairCode(code: string): string {
    const clean = code.replace(/[^a-zA-Z0-9]/g, '');
    if (clean.length === 8) {
      return `${clean.slice(0, 4)}-${clean.slice(4)}`;
    }
    return code;
  }

  async function loadWebhookConfig(devId: string) {
    whLoading = true;
    whError = '';
    whSecret = '';
    whClearHeaders = false;
    try {
      const cfg = await api.getDeviceWebhook(devId);
      whUrl = cfg.webhook_url ?? '';
      whSecretSet = Boolean(cfg.webhook_secret_set);
      whHeaderNames = Array.isArray(cfg.webhook_header_names) ? cfg.webhook_header_names : [];
      const rawEvents = Array.isArray(cfg.webhook_events)
        ? cfg.webhook_events
        : typeof cfg.webhook_events === 'string'
          ? cfg.webhook_events
              .split(',')
              .map((s) => s.trim())
              .filter(Boolean)
          : [];
      whEventsList = rawEvents.filter((ev) => commonEvents.includes(ev));
      whCustomEvents = rawEvents.filter((ev) => !commonEvents.includes(ev)).join(', ');
      whHeaders = [{ key: '', value: '' }];
      whVerifyTls = !cfg.webhook_insecure_skip_verify;
    } catch (err) {
      whError = err instanceof Error ? err.message : String(err);
    } finally {
      whLoading = false;
    }
  }

  function toggleCommonEvent(ev: string) {
    if (whEventsList.includes(ev)) {
      whEventsList = whEventsList.filter((item) => item !== ev);
    } else {
      whEventsList = [...whEventsList, ev];
    }
  }

  async function handleSaveWebhook(e: SubmitEvent) {
    e.preventDefault();
    const dev = inspectedDevice;
    if (!dev) return;
    whSaving = true;
    whError = '';

    const extraEvents = whCustomEvents
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    const mergedEvents = Array.from(new Set([...whEventsList, ...extraEvents]));

    const headersObj: Record<string, string> = {};
    for (const row of whHeaders) {
      const k = row.key.trim();
      const v = row.value.trim();
      if (k && v) {
        headersObj[k] = v;
      }
    }
    const hasHeaders = Object.keys(headersObj).length > 0;

    try {
      await api.patchDeviceWebhook(dev.device_id, {
        webhook_url: whUrl.trim() ? whUrl.trim() : null,
        ...(whSecret.trim() ? { webhook_secret: whSecret.trim() } : {}),
        webhook_events: mergedEvents,
        ...(hasHeaders
          ? { webhook_headers: headersObj }
          : whClearHeaders
            ? { webhook_headers: {} }
            : {}),
        webhook_insecure_skip_verify: !whVerifyTls,
      });
      whSecret = '';
      whClearHeaders = false;
      appStore.notifySuccess('Webhook configuration saved', dev.device_id);
      await appStore.loadDevices();
      await loadWebhookConfig(dev.device_id);
    } catch (err) {
      whError = err instanceof Error ? err.message : String(err);
    } finally {
      whSaving = false;
    }
  }

  async function handleTestWebhook() {
    const dev = inspectedDevice;
    if (!dev) return;
    whTesting = true;
    try {
      await api.testWebhook(dev.device_id, {
        url: whUrl.trim() || undefined,
        secret: whSecret.trim() || undefined,
      });
      appStore.notifySuccess('Test ping queued', dev.device_id);
    } catch (err) {
      appStore.notifyError('Test ping failed', err instanceof Error ? err.message : String(err));
    } finally {
      whTesting = false;
    }
  }

  async function handleReconnect(dev: DeviceInfo) {
    busyId = dev.device_id;
    try {
      await api.reconnectDevice(dev.device_id);
      appStore.notifySuccess('Reconnect initiated', dev.device_id);
      await appStore.loadDevices();
    } catch (err) {
      appStore.notifyError('Reconnect failed', err instanceof Error ? err.message : String(err));
    } finally {
      busyId = null;
    }
  }

  async function handleLogout(dev: DeviceInfo) {
    busyId = dev.device_id;
    try {
      await api.logoutDevice(dev.device_id);
      appStore.notifyInfo('Device logged out', dev.device_id);
      await appStore.loadDevices();
    } catch (err) {
      appStore.notifyError('Logout failed', err instanceof Error ? err.message : String(err));
    } finally {
      busyId = null;
    }
  }

  async function handleDelete(dev: DeviceInfo) {
    busyId = dev.device_id;
    try {
      await api.deleteDevice(dev.device_id);
      confirmDeleteId = null;
      if (inspectedDeviceId === dev.device_id) inspectedDeviceId = null;
      appStore.notifySuccess('Device deleted', dev.device_id);
      await appStore.loadDevices();
    } catch (err) {
      appStore.notifyError('Delete failed', err instanceof Error ? err.message : String(err));
    } finally {
      busyId = null;
    }
  }

  async function handleInspectDeviceStatus(dev: DeviceInfo) {
    liveDiagLoading = true;
    try {
      const [info, snap] = await Promise.all([
        api.getDevice(dev.device_id),
        api.getDeviceStatus(dev.device_id),
      ]);
      liveDiag = snap;
      profilePushName = info.push_name || snap.push_name || '';
      appStore.notifyInfo(
        `Status: ${dev.device_id}`,
        `${snap.is_connected ? 'Connected' : 'Disconnected'} · ${snap.is_logged_in ? 'Logged in' : 'Unpaired'}`,
      );
    } catch (err) {
      appStore.notifyError('Status check failed', err instanceof Error ? err.message : String(err));
    } finally {
      liveDiagLoading = false;
    }
  }

  async function handleUpdatePushName(e: SubmitEvent) {
    e.preventDefault();
    const dev = inspectedDevice;
    if (!dev || !profilePushName.trim()) return;
    profileSaving = true;
    try {
      await api.setPushName(dev.device_id, profilePushName.trim());
      appStore.notifySuccess('Push name updated', profilePushName.trim());
      await appStore.loadDevices();
    } catch (err) {
      appStore.notifyError('Push name failed', err instanceof Error ? err.message : String(err));
    } finally {
      profileSaving = false;
    }
  }

  async function handleUploadAvatar(e: SubmitEvent) {
    e.preventDefault();
    const dev = inspectedDevice;
    if (!dev || !avatarFile) return;
    avatarSaving = true;
    try {
      const fd = new FormData();
      fd.set('avatar', avatarFile);
      await api.setUserAvatar(dev.device_id, fd);
      appStore.notifySuccess('Account avatar updated', dev.device_id);
      avatarFile = null;
      if (avatarInputEl) avatarInputEl.value = '';
    } catch (err) {
      appStore.notifyError('Avatar upload failed', err instanceof Error ? err.message : String(err));
    } finally {
      avatarSaving = false;
    }
  }

  function selectDeviceForInspection(dev: DeviceInfo) {
    inspectedDeviceId = dev.device_id;
    confirmDeleteId = null;
    pairCode = '';
    pairError = '';
  }

  $effect(() => {
    const targetId = inspectedDevice?.device_id;
    if (targetId && targetId !== lastWebhookLoadedId) {
      lastWebhookLoadedId = targetId;
      void loadWebhookConfig(targetId);
    }
  });

  $effect(() => {
    const dev = inspectedDevice;
    if (!dev) {
      lastQrFetchedId = '';
      qrResult = null;
      renderedQrDataUrl = '';
      liveDiag = null;
      return;
    }
    if (dev.is_logged_in) {
      lastQrFetchedId = '';
      qrResult = null;
      renderedQrDataUrl = '';
      profilePushName = dev.push_name || '';
      return;
    }
    liveDiag = null;
    if (dev.device_id !== lastQrFetchedId) {
      lastQrFetchedId = dev.device_id;
      void fetchQr(dev.device_id);
    }
  });

  $effect(() => {
    const timer = setInterval(() => {
      if (countdown > 0) countdown -= 1;
    }, 1000);

    const unsub = appStore.onWsEvent((env) => {
      const target = inspectedDevice;
      if (!target || env.device_id !== target.device_id) return;
      if (env.event === 'device.qr') {
        const p = env.payload ?? {};
        const qr_code = (p.qr_code as string) || '';
        const qr_image_base64 = (p.qr_image_base64 as string) || '';
        const expires = (p.expires_in_secs as number) || (p.qr_duration as number) || 30;
        qrResult = {
          device_id: target.device_id,
          qr_code,
          qr_image_base64,
          expires_in_secs: expires,
        };
        countdown = expires;
        if (!qr_image_base64 && qr_code) {
          void renderQrFallback(qr_code);
        }
      } else if (env.event === 'device.pair_code') {
        const code = (env.payload?.pair_code as string) || '';
        if (code) pairCode = code;
      } else if (env.event === 'device.paired') {
        appStore.notifySuccess('Device paired', `${target.device_id} is now linked`);
        void appStore.loadDevices();
      }
    });

    return () => {
      clearInterval(timer);
      unsub();
    };
  });
</script>

<div class="page-shell space-y-5">
  <!-- View Header -->
  <header class="page-header">
    <div>
      <h1>Device Fleet &amp; Pairing</h1>
      <p>
        Select a WhatsApp device slot to pair, configure its webhook endpoint, or manage its profile.
      </p>
    </div>

    <div class="flex items-center gap-2">
      <button
        type="button"
        onclick={() => void appStore.loadDevices()}
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <Icon name="refresh" class={`w-3.5 h-3.5 ${appStore.devicesLoading ? 'animate-spin' : ''}`} />
        Refresh
      </button>
      <button
        type="button"
        onclick={() => (showCreate = true)}
        class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-semibold btn-primary"
      >
        <Icon name="plus" class="w-3.5 h-3.5" />
        Add Device
      </button>
    </div>
  </header>

  {#if appStore.devicesLoading && appStore.devices.length === 0}
    <div class="golden-split items-start">
      <div class="surface-card p-4 space-y-3 animate-pulse">
        {#each [1, 2, 3] as n (n)}
          <div class="h-14 rounded bg-[var(--bg-inset)]"></div>
        {/each}
      </div>
      <div class="surface-card p-6 space-y-4 animate-pulse">
        <div class="h-5 w-44 rounded bg-[var(--bg-inset)]"></div>
        <div class="h-36 w-full rounded bg-[var(--bg-inset)]"></div>
      </div>
    </div>
  {:else if appStore.devices.length === 0}
    <div class="surface-card p-10 text-center space-y-3">
      <div
        class="w-11 h-11 rounded-lg border flex items-center justify-center mx-auto"
        style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
      >
        <Icon name="devices" class="w-5 h-5" />
      </div>
      <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">No device slots registered</h2>
      <p class="text-[13px] text-[var(--ink-secondary)] max-w-md mx-auto">
        Create your first multi-device slot to pair a WhatsApp account via live QR code or 8-character phone pairing code.
      </p>
      <button
        type="button"
        onclick={() => (showCreate = true)}
        class="inline-flex items-center gap-1.5 px-4 py-2 text-xs font-semibold btn-primary"
      >
        <Icon name="plus" class="w-4 h-4" />
        Add Device
      </button>
    </div>
  {:else}
    <!-- Golden Ratio Master-Detail Split (38.2% Fleet List / 61.8% Inspector) -->
    <div class="golden-split items-start">
      <!-- Left (38.2%): Device Fleet List -->
      <section class="surface-card overflow-hidden">
        <div
          class="px-4 py-3 border-b flex items-center justify-between gap-2"
          style="border-color: var(--border-hairline);"
        >
          <span class="text-xs font-semibold text-[var(--ink-primary)]">
            Device Fleet ({appStore.devices.length})
          </span>
          <span class="text-[11px] text-[var(--ink-muted)] tabular-nums">
            {appStore.devices.filter((d) => d.is_connected && d.is_logged_in).length} online
          </span>
        </div>

        <div class="max-h-[680px] overflow-y-auto">
          {#each appStore.devices as dev (dev.device_id)}
            {@const isActive = appStore.activeDeviceId === dev.device_id}
            {@const isInspected = inspectedDevice?.device_id === dev.device_id}
            <button
              type="button"
              onclick={() => selectDeviceForInspection(dev)}
              class={`w-full px-4 py-3 text-left transition-colors flex items-start justify-between gap-3 border ${
                isInspected
                  ? 'bg-[var(--pine-soft)]'
                  : 'bg-[var(--bg-surface)] hover:bg-[var(--bg-hover)] border-x-0 border-t-0 last:border-b-0'
              }`}
              style={isInspected
                ? 'border-color: var(--pine-accent);'
                : 'border-color: var(--border-hairline);'}
            >
              <div class="min-w-0 flex-1 space-y-1">
                <div class="flex items-center gap-2">
                  <span
                    class="w-2 h-2 rounded-full shrink-0"
                    style={`background-color: ${
                      dev.is_connected && dev.is_logged_in
                        ? 'var(--ok-text)'
                        : dev.is_logged_in
                          ? 'var(--warn-text)'
                          : 'var(--danger-text)'
                    };`}
                    aria-hidden="true"
                  ></span>
                  <span class="text-[13px] font-semibold text-[var(--ink-primary)] truncate">
                    {dev.device_id}
                  </span>
                  {#if isActive}
                    <span
                      class="px-1.5 py-0.5 rounded text-[10px] font-semibold border shrink-0"
                      style="background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);"
                    >
                      Active
                    </span>
                  {/if}
                </div>

                <div class="text-xs text-[var(--ink-secondary)] truncate pl-4">
                  {dev.push_name || dev.display_name || (dev.is_logged_in ? 'Linked account' : 'Needs pairing')}
                </div>

                <div
                  class="text-[11px] mono-data truncate pl-4"
                  style={`color: ${isInspected ? 'var(--ink-secondary)' : 'var(--ink-muted)'};`}
                >
                  {dev.jid || 'Unpaired slot'}
                </div>
              </div>

              <div class="shrink-0 flex flex-col items-end gap-1.5">
                {#if !dev.is_logged_in}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);"
                  >
                    Unpaired
                  </span>
                {:else if dev.webhook_secret_set}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-primary);"
                  >
                    HMAC
                  </span>
                {:else if dev.webhook_url}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
                  >
                    Webhook
                  </span>
                {:else}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-muted);"
                  >
                    No Hook
                  </span>
                {/if}
              </div>
            </button>
          {/each}
        </div>
      </section>

      <!-- Right (61.8%): Active Device Inspector -->
      <section id="pairing-workbench" class="surface-card overflow-hidden">
        {#if inspectedDevice}
          {@const dev = inspectedDevice}
          {@const isActive = appStore.activeDeviceId === dev.device_id}
          {@const isBusy = busyId === dev.device_id}

          <!-- Inspector Header -->
          <div
            class="px-5 py-4 border-b flex flex-wrap items-center justify-between gap-3"
            style="border-color: var(--border-hairline);"
          >
            <div class="min-w-0">
              <div class="flex items-center gap-2.5 flex-wrap">
                <h2 class="text-base font-semibold text-[var(--ink-primary)] truncate">
                  {dev.device_id}
                </h2>
                <span
                  class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                  style={dev.is_connected && dev.is_logged_in
                    ? 'background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);'
                    : dev.is_logged_in
                      ? 'background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);'
                      : 'background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);'}
                >
                  {#if dev.is_connected && dev.is_logged_in}
                    Connected
                  {:else if dev.is_logged_in}
                    Reconnect Ready
                  {:else}
                    Needs Pairing
                  {/if}
                </span>
              </div>
              <p class="text-xs text-[var(--ink-secondary)] mt-1 truncate">
                <span class="mono-data">{dev.jid || 'No JID assigned'}</span>
                {#if dev.push_name || dev.display_name}
                  <span> &middot; {dev.push_name || dev.display_name}</span>
                {/if}
              </p>
            </div>

            <div class="flex items-center gap-2 shrink-0">
              <button
                type="button"
                onclick={() => appStore.selectDevice(dev.device_id)}
                class={`px-3 py-1.5 text-xs font-semibold ${isActive ? 'btn-primary' : 'btn-secondary'}`}
              >
                {isActive ? 'Active Device' : 'Set Active'}
              </button>
              {#if dev.is_logged_in}
                <button
                  type="button"
                  onclick={() => void handleReconnect(dev)}
                  disabled={isBusy}
                  class="px-3 py-1.5 text-xs font-medium btn-secondary"
                >
                  Reconnect
                </button>
              {/if}
            </div>
          </div>

          <!-- Inspector Tabs -->
          <div
            class="px-5 border-b flex items-center gap-1 overflow-x-auto"
            style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
            role="tablist"
            aria-label="Device inspector sections"
          >
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === 'pairing'}
              onclick={() => (activeTab = 'pairing')}
              class="inline-flex items-center gap-1.5 px-3 py-2.5 text-xs font-medium border-b-2 transition-colors whitespace-nowrap hover:text-[var(--ink-primary)]"
              style={activeTab === 'pairing'
                ? 'border-color: var(--pine-accent); color: var(--pine-ink); font-weight: 600;'
                : 'border-color: transparent; color: var(--ink-secondary);'}
            >
              <Icon name="qr" class="w-3.5 h-3.5" />
              Pairing &amp; Status
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === 'webhook'}
              onclick={() => (activeTab = 'webhook')}
              class="inline-flex items-center gap-1.5 px-3 py-2.5 text-xs font-medium border-b-2 transition-colors whitespace-nowrap hover:text-[var(--ink-primary)]"
              style={activeTab === 'webhook'
                ? 'border-color: var(--pine-accent); color: var(--pine-ink); font-weight: 600;'
                : 'border-color: transparent; color: var(--ink-secondary);'}
            >
              <Icon name="webhooks" class="w-3.5 h-3.5" />
              Webhook Config
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={activeTab === 'profile'}
              onclick={() => (activeTab = 'profile')}
              class="inline-flex items-center gap-1.5 px-3 py-2.5 text-xs font-medium border-b-2 transition-colors whitespace-nowrap hover:text-[var(--ink-primary)]"
              style={activeTab === 'profile'
                ? 'border-color: var(--pine-accent); color: var(--pine-ink); font-weight: 600;'
                : 'border-color: transparent; color: var(--ink-secondary);'}
            >
              <Icon name="sliders" class="w-3.5 h-3.5" />
              Profile &amp; Danger Zone
            </button>
          </div>

          <!-- Tab Content -->
          <div class="p-5">
            {#if activeTab === 'pairing'}
              {#if dev.is_logged_in}
                <div class="space-y-4">
                  <div class="surface-inset p-4 flex flex-wrap items-center justify-between gap-3">
                    <div class="min-w-0 space-y-1">
                      <div class="text-sm font-semibold text-[var(--ink-primary)]">
                        Session linked &amp; authenticated
                      </div>
                      <div class="text-xs mono-data text-[var(--ink-secondary)] truncate">
                        {dev.jid}
                      </div>
                      <div class="text-[11px] text-[var(--ink-muted)]">
                        Logout from Profile &amp; Danger Zone to re-pair with a new QR or pairing code.
                      </div>
                    </div>
                    <div class="flex items-center gap-2">
                      <button
                        type="button"
                        onclick={() => void handleInspectDeviceStatus(dev)}
                        disabled={liveDiagLoading}
                        class="px-3 py-1.5 text-xs font-medium btn-secondary"
                      >
                        {liveDiagLoading ? 'Checking...' : 'Check Live Status'}
                      </button>
                      <button
                        type="button"
                        onclick={() => void handleLogout(dev)}
                        disabled={isBusy}
                        class="px-3 py-1.5 text-xs font-medium btn-secondary"
                      >
                        Logout
                      </button>
                    </div>
                  </div>

                  {#if liveDiag && liveDiag.device_id === dev.device_id}
                    <dl class="surface-inset p-4 text-xs space-y-2">
                      <div class="flex items-center justify-between gap-3">
                        <dt class="text-[var(--ink-secondary)]">Runtime State</dt>
                        <dd class="mono-data font-medium text-[var(--ink-primary)]">
                          {liveDiag.is_connected ? 'connected' : 'disconnected'} / {liveDiag.is_logged_in ? 'logged_in' : 'unpaired'}
                        </dd>
                      </div>
                      {#if liveDiag.ad_jid}
                        <div class="flex items-center justify-between gap-3">
                          <dt class="text-[var(--ink-secondary)]">AD JID</dt>
                          <dd class="mono-data text-[var(--ink-primary)] truncate">{liveDiag.ad_jid}</dd>
                        </div>
                      {/if}
                      {#if liveDiag.push_name}
                        <div class="flex items-center justify-between gap-3">
                          <dt class="text-[var(--ink-secondary)]">Push Name</dt>
                          <dd class="font-medium text-[var(--ink-primary)]">{liveDiag.push_name}</dd>
                        </div>
                      {/if}
                    </dl>
                  {/if}
                </div>
              {:else}
                <div class="space-y-4">
                  <div class="flex flex-wrap items-center justify-between gap-3">
                    <div>
                      <h3 class="text-sm font-semibold text-[var(--ink-primary)]">Link WhatsApp Account</h3>
                      <p class="text-xs text-[var(--ink-secondary)]">
                        Choose QR scan or 8-character phone number pairing.
                      </p>
                    </div>

                    <div
                      class="inline-flex p-0.5 rounded-md border"
                      style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
                    >
                      <button
                        type="button"
                        onclick={() => (pairMode = 'qr')}
                        class="px-3 py-1 rounded text-xs font-medium transition-colors hover:text-[var(--ink-primary)]"
                        style={pairMode === 'qr'
                          ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                          : 'color: var(--ink-secondary); border: 1px solid transparent;'}
                      >
                        QR Code
                      </button>
                      <button
                        type="button"
                        onclick={() => (pairMode = 'code')}
                        class="px-3 py-1 rounded text-xs font-medium transition-colors hover:text-[var(--ink-primary)]"
                        style={pairMode === 'code'
                          ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                          : 'color: var(--ink-secondary); border: 1px solid transparent;'}
                      >
                        8-Char Phone Code
                      </button>
                    </div>
                  </div>

                  {#if pairMode === 'qr'}
                    <div class="surface-inset p-5 flex flex-col sm:flex-row items-center gap-5">
                      <div
                        class="w-40 h-40 rounded-md border shrink-0 flex items-center justify-center overflow-hidden"
                        style={qrSrc
                          ? 'background-color: #FFFFFF; border-color: var(--border-hairline);'
                          : 'background-color: var(--bg-surface); border-color: var(--border-hairline);'}
                      >
                        {#if qrLoading}
                          <Icon name="refresh" class="w-5 h-5 animate-spin text-[var(--ink-muted)]" />
                        {:else if qrSrc}
                          <img
                            src={qrSrc}
                            alt="WhatsApp Pairing QR"
                            class="w-full h-full object-contain p-2 bg-white"
                          />
                        {:else}
                          <span class="text-[11px] text-[var(--ink-muted)] px-2 text-center">
                            {qrError ? 'QR unavailable' : 'No QR'}
                          </span>
                        {/if}
                      </div>

                      <div class="space-y-2.5 text-xs min-w-0 flex-1">
                        <div class="font-semibold text-[var(--ink-primary)]">
                          Scan with WhatsApp Linked Devices
                        </div>
                        <p class="text-[var(--ink-secondary)] leading-relaxed">
                          Open WhatsApp &rarr; Settings &rarr; Linked Devices &rarr; Link a Device.
                        </p>
                        {#if qrError}
                          <p class="text-[11px]" style="color: var(--danger-text);">{qrError}</p>
                        {/if}
                        <div class="flex flex-wrap items-center gap-2 pt-1">
                          <span
                            class="px-2.5 py-1 rounded border text-xs mono-data text-[var(--ink-primary)]"
                            style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
                          >
                            Expires in {countdown}s
                          </span>
                          <button
                            type="button"
                            onclick={() => void fetchQr(dev.device_id)}
                            disabled={qrLoading}
                            class="px-3 py-1 text-xs font-medium btn-secondary"
                          >
                            Refresh QR
                          </button>
                        </div>
                      </div>
                    </div>
                  {:else}
                    <form onsubmit={requestPairCode} class="surface-inset p-5 space-y-3">
                      <div>
                        <label for="inline-pair-phone" class="block text-xs font-medium text-[var(--ink-primary)] mb-1.5">
                          International Phone (digits only)
                        </label>
                        <div class="flex gap-2">
                          <input
                            id="inline-pair-phone"
                            type="text"
                            bind:value={pairPhone}
                            placeholder="14155550142"
                            required
                            class="flex-1 px-3 py-1.5 text-xs mono-data field-control"
                          />
                          <button
                            type="submit"
                            disabled={pairLoading}
                            class="px-3.5 py-1.5 text-xs font-semibold btn-primary"
                          >
                            {pairLoading ? 'Generating...' : 'Get Code'}
                          </button>
                        </div>
                      </div>
                      {#if pairError}
                        <div class="text-xs" style="color: var(--danger-text);">{pairError}</div>
                      {/if}
                      {#if pairCode}
                        <div
                          class="p-3.5 rounded-md border flex items-center justify-between"
                          style="background-color: var(--pine-soft); border-color: var(--pine-border);"
                        >
                          <span class="text-lg mono-data font-bold tracking-widest text-[var(--ink-primary)]">
                            {formatPairCode(pairCode)}
                          </span>
                          <button
                            type="button"
                            onclick={async () => {
                              if (await copyToClipboard(pairCode)) {
                                appStore.notifyInfo('Copied pairing code');
                              }
                            }}
                            class="text-xs font-semibold inline-flex items-center gap-1 text-[var(--pine-ink)] hover:underline"
                          >
                            <Icon name="copy" class="w-3.5 h-3.5" />
                            Copy
                          </button>
                        </div>
                      {/if}
                    </form>
                  {/if}
                </div>
              {/if}
            {:else if activeTab === 'webhook'}
              <form onsubmit={handleSaveWebhook} class="space-y-4">
                <div class="flex flex-wrap items-center justify-between gap-2">
                  <div>
                    <h3 class="text-sm font-semibold text-[var(--ink-primary)]">
                      Per-Device Webhook
                    </h3>
                    <p class="text-xs text-[var(--ink-secondary)]">
                      Route events for <span class="mono-data text-[var(--ink-primary)]">{dev.device_id}</span> with optional HMAC-SHA256 signing.
                    </p>
                  </div>
                  {#if whSecretSet}
                    <span
                      class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                      style="background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);"
                    >
                      HMAC-SHA256 Active
                    </span>
                  {:else}
                    <span
                      class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                      style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
                    >
                      No Secret Set
                    </span>
                  {/if}
                </div>

                {#if whLoading}
                  <div class="text-xs text-[var(--ink-secondary)] py-6">Loading webhook configuration...</div>
                {:else}
                  <div class="grid grid-cols-1 md:grid-cols-2 gap-3.5">
                    <div class="md:col-span-2">
                      <label for="wb-wh-url" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                        Webhook URL <span class="text-[var(--ink-muted)] font-normal">(leave blank to clear)</span>
                      </label>
                      <input
                        id="wb-wh-url"
                        type="url"
                        bind:value={whUrl}
                        placeholder="https://hooks.acme.internal/whatsapp"
                        class="w-full px-3 py-1.5 text-xs mono-data field-control"
                      />
                    </div>

                    <div>
                      <label for="wb-wh-secret" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                        HMAC Signing Secret
                      </label>
                      <input
                        id="wb-wh-secret"
                        type="password"
                        bind:value={whSecret}
                        placeholder={whSecretSet ? 'Leave blank to retain existing secret' : 'Optional signing secret'}
                        class="w-full px-3 py-1.5 text-xs field-control"
                      />
                    </div>

                    <div>
                      <label for="wb-wh-extra" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
                        Additional Events (comma list)
                      </label>
                      <input
                        id="wb-wh-extra"
                        type="text"
                        bind:value={whCustomEvents}
                        placeholder="message.reaction, group.update"
                        class="w-full px-3 py-1.5 text-xs mono-data field-control"
                      />
                    </div>
                  </div>

                  <div class="grid grid-cols-1 md:grid-cols-2 gap-4 pt-1">
                    <div>
                      <div class="text-xs font-medium text-[var(--ink-primary)] mb-2">Event Filters</div>
                      <div class="grid grid-cols-2 gap-2">
                        {#each commonEvents as ev (ev)}
                          <label class="inline-flex items-center gap-1.5 text-xs mono-data text-[var(--ink-primary)] cursor-pointer">
                            <input
                              type="checkbox"
                              checked={whEventsList.includes(ev)}
                              onchange={() => toggleCommonEvent(ev)}
                              class="rounded accent-[var(--pine-accent)]"
                            />
                            <span class="truncate">{ev}</span>
                          </label>
                        {/each}
                      </div>
                    </div>

                    <div>
                      <div class="flex items-center justify-between gap-2 mb-2">
                        <span class="text-xs font-medium text-[var(--ink-primary)]">Custom Headers</span>
                        <div class="flex items-center gap-2.5">
                          {#if whHeaderNames.length > 0 && !whClearHeaders}
                            <button
                              type="button"
                              onclick={() => {
                                whClearHeaders = true;
                                whHeaders = [{ key: '', value: '' }];
                              }}
                              class="text-[11px] font-medium hover:underline"
                              style="color: var(--danger-text);"
                            >
                              Clear Saved
                            </button>
                          {:else if whClearHeaders}
                            <button
                              type="button"
                              onclick={() => (whClearHeaders = false)}
                              class="text-[11px] font-medium text-[var(--ink-secondary)] hover:underline"
                            >
                              Undo Clear
                            </button>
                          {/if}
                          <button
                            type="button"
                            onclick={() => {
                              whClearHeaders = false;
                              whHeaders = [...whHeaders, { key: '', value: '' }];
                            }}
                            class="text-[11px] font-semibold hover:underline"
                            style="color: var(--pine-ink);"
                          >
                            + Add Header
                          </button>
                        </div>
                      </div>

                      {#if whClearHeaders}
                        <div
                          class="text-[11px] px-2.5 py-1.5 rounded border mb-2"
                          style="background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);"
                        >
                          Saved custom headers will be cleared on Save Webhook.
                        </div>
                      {:else if whHeaderNames.length > 0}
                        <div class="flex flex-wrap items-center gap-1 mb-2">
                          <span class="text-[11px] text-[var(--ink-secondary)]">Saved:</span>
                          {#each whHeaderNames as hName (hName)}
                            <span
                              class="px-1.5 py-0.5 rounded-full border text-[11px] mono-data"
                              style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-primary);"
                            >
                              {hName}
                            </span>
                          {/each}
                        </div>
                      {/if}

                      <div class="space-y-1.5">
                        {#each whHeaders as row, idx (idx)}
                          <div class="flex items-center gap-1.5">
                            <input
                              type="text"
                              bind:value={row.key}
                              placeholder="X-Tenant-ID"
                              class="w-1/2 px-2 py-1 text-xs mono-data field-control"
                            />
                            <input
                              type="text"
                              bind:value={row.value}
                              placeholder="value"
                              class="w-1/2 px-2 py-1 text-xs mono-data field-control"
                            />
                            {#if whHeaders.length > 1}
                              <button
                                type="button"
                                onclick={() => (whHeaders = whHeaders.filter((_, i) => i !== idx))}
                                class="p-1 text-[var(--ink-muted)] hover:text-[var(--danger-text)]"
                                aria-label="Remove header row"
                              >
                                <Icon name="x" class="w-3.5 h-3.5" />
                              </button>
                            {/if}
                          </div>
                        {/each}
                      </div>
                    </div>
                  </div>

                  {#if whError}
                    <div
                      class="p-2.5 rounded-md border text-xs"
                      style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
                    >
                      {whError}
                    </div>
                  {/if}

                  <div
                    class="pt-3.5 border-t flex flex-wrap items-center justify-between gap-3"
                    style="border-color: var(--border-hairline);"
                  >
                    <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
                      <input
                        type="checkbox"
                        bind:checked={whVerifyTls}
                        class="rounded accent-[var(--pine-accent)]"
                      />
                      Verify TLS certificates on delivery
                    </label>

                    <div class="flex items-center gap-2">
                      <button
                        type="button"
                        onclick={() => void handleTestWebhook()}
                        disabled={whTesting}
                        class="px-3 py-1.5 text-xs font-medium btn-secondary"
                      >
                        {whTesting ? 'Sending...' : 'Send Test Ping'}
                      </button>
                      <button
                        type="submit"
                        disabled={whSaving}
                        class="px-3.5 py-1.5 text-xs font-semibold btn-primary"
                      >
                        {whSaving ? 'Saving...' : 'Save Webhook'}
                      </button>
                    </div>
                  </div>
                {/if}
              </form>
            {:else}
              <!-- Profile & Danger Zone -->
              <div class="space-y-4">
                <div class="surface-inset p-4 flex flex-wrap items-center justify-between gap-3 text-xs">
                  <div>
                    <div class="font-medium text-[var(--ink-primary)]">Sender Reference</div>
                    <div class="text-[var(--ink-muted)] mt-0.5">
                      Stable identifier used to lock blast campaigns to this device slot.
                    </div>
                  </div>
                  {#if dev.sender_ref}
                    <button
                      type="button"
                      onclick={async () => {
                        if (dev.sender_ref && (await copyToClipboard(dev.sender_ref))) {
                          appStore.notifyInfo('Copied sender_ref', dev.sender_ref);
                        }
                      }}
                      class="inline-flex items-center gap-1.5 px-2.5 py-1.5 rounded border mono-data text-xs btn-secondary"
                      title={`Copy ${dev.sender_ref}`}
                    >
                      <span>{dev.sender_ref.slice(0, 16)}</span>
                      <Icon name="copy" class="w-3.5 h-3.5 text-[var(--ink-muted)]" />
                    </button>
                  {:else}
                    <span class="mono-data text-[var(--ink-muted)]">Not assigned</span>
                  {/if}
                </div>

                {#if dev.is_logged_in}
                  <form onsubmit={handleUpdatePushName} class="surface-inset p-4 space-y-2">
                    <label for="dev-push-name" class="block text-xs font-medium text-[var(--ink-primary)]">
                      Account Push Name
                    </label>
                    <div class="flex gap-2">
                      <input
                        id="dev-push-name"
                        type="text"
                        bind:value={profilePushName}
                        placeholder="Display push name"
                        required
                        class="flex-1 px-3 py-1.5 text-xs field-control"
                      />
                      <button
                        type="submit"
                        disabled={profileSaving || !profilePushName.trim()}
                        class="px-3.5 py-1.5 text-xs font-medium btn-secondary"
                      >
                        {profileSaving ? 'Saving...' : 'Save Name'}
                      </button>
                    </div>
                  </form>

                  <form onsubmit={handleUploadAvatar} class="surface-inset p-4 space-y-2">
                    <label for="dev-avatar-file" class="block text-xs font-medium text-[var(--ink-primary)]">
                      Profile Avatar Image
                    </label>
                    <div class="flex flex-wrap items-center gap-2">
                      <input
                        id="dev-avatar-file"
                        bind:this={avatarInputEl}
                        type="file"
                        accept="image/*"
                        onchange={(e) => {
                          avatarFile = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
                        }}
                        class="flex-1 min-w-[180px] text-xs text-[var(--ink-secondary)] file:mr-2 file:py-1 file:px-2.5 file:rounded-md file:border file:border-[var(--border-strong)] file:bg-[var(--bg-surface)] file:text-xs file:text-[var(--ink-primary)]"
                      />
                      <button
                        type="submit"
                        disabled={avatarSaving || !avatarFile}
                        class="px-3.5 py-1.5 text-xs font-medium btn-secondary"
                      >
                        {avatarSaving ? 'Uploading...' : 'Set Avatar'}
                      </button>
                    </div>
                  </form>
                {:else}
                  <div class="surface-inset p-4 text-xs text-[var(--ink-secondary)]">
                    Pair this device first to edit its WhatsApp push name and profile avatar.
                  </div>
                {/if}

                <!-- Danger Zone -->
                <div
                  class="p-4 rounded-md border space-y-3"
                  style="background-color: var(--danger-bg); border-color: var(--danger-border);"
                >
                  <div>
                    <h3 class="text-xs font-semibold" style="color: var(--danger-text);">
                      Session &amp; Slot Controls
                    </h3>
                    <p class="text-xs text-[var(--ink-secondary)] mt-0.5">
                      Logging out unlinks the WhatsApp session. Deleting removes the device slot and its local state.
                    </p>
                  </div>

                  <div class="flex flex-wrap items-center justify-between gap-2">
                    <div class="flex items-center gap-2">
                      {#if dev.is_logged_in}
                        <button
                          type="button"
                          onclick={() => void handleLogout(dev)}
                          disabled={isBusy}
                          class="px-3 py-1.5 text-xs font-medium btn-secondary"
                        >
                          Logout Session
                        </button>
                      {/if}
                    </div>

                    <div class="flex items-center gap-2">
                      {#if confirmDeleteId === dev.device_id}
                        <button
                          type="button"
                          onclick={() => void handleDelete(dev)}
                          disabled={isBusy}
                          class="px-3 py-1.5 text-xs font-semibold btn-danger"
                        >
                          Confirm Delete
                        </button>
                        <button
                          type="button"
                          onclick={() => (confirmDeleteId = null)}
                          class="px-3 py-1.5 text-xs font-medium btn-secondary"
                        >
                          Cancel
                        </button>
                      {:else}
                        <button
                          type="button"
                          onclick={() => (confirmDeleteId = dev.device_id)}
                          class="px-3 py-1.5 text-xs font-semibold btn-danger"
                        >
                          Delete Device
                        </button>
                      {/if}
                    </div>
                  </div>
                </div>
              </div>
            {/if}
          </div>
        {/if}
      </section>
    </div>
  {/if}
</div>

{#if showCreate}
  <CreateDeviceModal
    onClose={() => (showCreate = false)}
    onCreated={() => void appStore.loadDevices()}
  />
{/if}
