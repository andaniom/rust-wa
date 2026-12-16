<script lang="ts">
  import QRCode from 'qrcode';
  import Icon from '../components/Icon.svelte';
  import CreateDeviceModal from '../components/CreateDeviceModal.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import { copyToClipboard } from '../lib/format';
  import type { DeviceInfo, DeviceStatus, QrLoginResult } from '../lib/types';

  let showCreate = $state(false);
  let busyId = $state<string | null>(null);
  let confirmDeleteId = $state<string | null>(null);

  // Pairing workbench target
  let pairingDeviceId = $state<string | null>(null);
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

  // Account profile & live status inspection (for paired devices)
  let liveDiag = $state<DeviceStatus | null>(null);
  let liveDiagLoading = $state(false);
  let profilePushName = $state('');
  let profileSaving = $state(false);
  let avatarFile = $state<File | null>(null);
  let avatarInputEl = $state<HTMLInputElement | null>(null);
  let avatarSaving = $state(false);

  // Webhook workbench target
  let webhookDeviceId = $state<string | null>(null);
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

  let pairingDevice = $derived.by(() => {
    if (pairingDeviceId) {
      return appStore.devices.find((d) => d.device_id === pairingDeviceId) ?? null;
    }
    return appStore.devices.find((d) => !d.is_logged_in) ?? appStore.activeDevice ?? null;
  });

  let webhookDevice = $derived.by(() => {
    if (webhookDeviceId) {
      return appStore.devices.find((d) => d.device_id === webhookDeviceId) ?? null;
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
    const dev = pairingDevice;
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
          ? cfg.webhook_events.split(',').map((s) => s.trim()).filter(Boolean)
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
    const dev = webhookDevice;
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
    const dev = webhookDevice;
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
      if (pairingDeviceId === dev.device_id) pairingDeviceId = null;
      if (webhookDeviceId === dev.device_id) webhookDeviceId = null;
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
    const dev = pairingDevice;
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
    const dev = pairingDevice;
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

  function startPairing(dev: DeviceInfo) {
    const sameTarget = pairingDevice?.device_id === dev.device_id;
    pairingDeviceId = dev.device_id;
    pairMode = 'qr';
    qrResult = null;
    renderedQrDataUrl = '';
    pairCode = '';
    if (sameTarget && !dev.is_logged_in) {
      void fetchQr(dev.device_id);
    }
    document.getElementById('pairing-workbench')?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  }

  function startWebhookEdit(dev: DeviceInfo) {
    webhookDeviceId = dev.device_id;
    document.getElementById('pairing-workbench')?.scrollIntoView({ behavior: 'smooth', block: 'nearest' });
  }

  $effect(() => {
    const targetId = webhookDevice?.device_id;
    if (targetId && targetId !== lastWebhookLoadedId) {
      lastWebhookLoadedId = targetId;
      void loadWebhookConfig(targetId);
    }
  });

  $effect(() => {
    const dev = pairingDevice;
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
      const target = pairingDevice;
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

<div class="space-y-5">
  <!-- View Header -->
  <div class="flex flex-wrap items-start justify-between gap-4">
    <div>
      <h1 class="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
        Account Fleet &amp; Pairing
      </h1>
      <p class="text-[13px] text-[var(--ink-secondary)] mt-0.5">
        Manage registered WhatsApp device slots, active session routing, and per-device webhook endpoints.
      </p>
    </div>

    <div class="flex items-center gap-2">
      <button
        type="button"
        onclick={() => void appStore.loadDevices()}
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <Icon name="refresh" class={`w-3.5 h-3.5 ${appStore.devicesLoading ? 'animate-spin' : ''}`} />
        Refresh Fleet
      </button>
      <button
        type="button"
        onclick={() => (showCreate = true)}
        class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-semibold btn-primary"
      >
        <Icon name="plus" class="w-3.5 h-3.5" />
        New Device Slot
      </button>
    </div>
  </div>

  <!-- Device Fleet Grid -->
  {#if appStore.devicesLoading && appStore.devices.length === 0}
    <div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
      {#each [1, 2, 3] as n (n)}
        <div class="surface-card p-5 space-y-3 animate-pulse">
          <div class="h-4 w-32 rounded bg-[var(--bg-inset)]"></div>
          <div class="h-3 w-48 rounded bg-[var(--bg-inset)]"></div>
          <div class="h-16 w-full rounded bg-[var(--bg-inset)]"></div>
        </div>
      {/each}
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
        Create Device Slot
      </button>
    </div>
  {:else}
    <div class="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-4">
      {#each appStore.devices as dev (dev.device_id)}
        {@const isActive = appStore.activeDeviceId === dev.device_id}
        {@const isBusy = busyId === dev.device_id}
        <article
          class="surface-card p-4 flex flex-col justify-between gap-4 transition-colors"
          style={isActive ? 'border-color: var(--pine-600);' : ''}
        >
          <div class="space-y-3">
            <!-- Card Header -->
            <div class="flex items-start justify-between gap-2">
              <div class="min-w-0">
                <div class="flex items-center gap-2 flex-wrap">
                  <button
                    type="button"
                    onclick={() => appStore.selectDevice(dev.device_id)}
                    class="text-sm font-semibold text-[var(--ink-primary)] hover:underline text-left truncate"
                  >
                    {dev.device_id}
                  </button>
                  {#if isActive}
                    <span
                      class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                      style="background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-700);"
                    >
                      Active
                    </span>
                  {/if}
                </div>
                <div
                  class="text-xs font-medium mt-1"
                  style={`color: ${
                    dev.is_connected && dev.is_logged_in
                      ? 'var(--ok-text)'
                      : dev.is_logged_in
                        ? 'var(--warn-text)'
                        : 'var(--danger-text)'
                  };`}
                >
                  {#if dev.is_connected && dev.is_logged_in}
                    Connected &amp; Logged In
                  {:else if dev.is_logged_in}
                    Disconnected · Reconnect Ready
                  {:else}
                    Disconnected · Needs Pairing
                  {/if}
                </div>
              </div>

              <div class="shrink-0 flex items-center gap-1.5">
                {#if !dev.is_logged_in}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
                  >
                    Unpaired
                  </span>
                {:else if dev.webhook_secret_set}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-primary);"
                  >
                    HMAC Set
                  </span>
                {:else if dev.webhook_url}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-secondary);"
                  >
                    Webhook Set
                  </span>
                {:else}
                  <span
                    class="px-2 py-0.5 rounded-full text-[11px] font-medium border"
                    style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-muted);"
                  >
                    No Webhook
                  </span>
                {/if}
              </div>
            </div>

            <!-- Key-Value Metadata -->
            <dl
              class="pt-3 border-t space-y-1.5 text-xs"
              style="border-color: var(--border-hairline);"
            >
              <div class="flex items-center justify-between gap-3">
                <dt class="text-[var(--ink-secondary)] shrink-0">JID</dt>
                <dd class="mono-data text-[var(--ink-primary)] truncate">{dev.jid || '—'}</dd>
              </div>
              <div class="flex items-center justify-between gap-3">
                <dt class="text-[var(--ink-secondary)] shrink-0">Push Name</dt>
                <dd class="text-[var(--ink-primary)] font-medium truncate">
                  {dev.push_name || dev.display_name || '—'}
                </dd>
              </div>
              <div class="flex items-center justify-between gap-3">
                <dt class="text-[var(--ink-secondary)] shrink-0">Sender Ref</dt>
                <dd class="min-w-0">
                  {#if dev.sender_ref}
                    <button
                      type="button"
                      onclick={async () => {
                        if (dev.sender_ref && (await copyToClipboard(dev.sender_ref))) {
                          appStore.notifyInfo('Copied sender_ref', dev.sender_ref);
                        }
                      }}
                      class="inline-flex items-center gap-1 mono-data text-[var(--ink-primary)] hover:underline"
                      title={`Copy ${dev.sender_ref}`}
                    >
                      <span>{dev.sender_ref.slice(0, 12)}</span>
                      <Icon name="copy" class="w-3 h-3 text-[var(--ink-muted)]" />
                    </button>
                  {:else}
                    <span class="mono-data text-[var(--ink-muted)]">—</span>
                  {/if}
                </dd>
              </div>
              <div class="flex items-center justify-between gap-3">
                <dt class="text-[var(--ink-secondary)] shrink-0">Webhook</dt>
                <dd class="mono-data text-[var(--ink-secondary)] truncate max-w-[200px]">
                  {dev.webhook_url || 'Global / None'}
                </dd>
              </div>
            </dl>
          </div>

          <!-- Action Footer -->
          <div
            class="pt-3 border-t flex flex-wrap items-center justify-between gap-2"
            style="border-color: var(--border-hairline);"
          >
            {#if !dev.is_logged_in}
              <div class="flex items-center gap-1.5 flex-1">
                <button
                  type="button"
                  onclick={() => startPairing(dev)}
                  class="flex-1 inline-flex items-center justify-center gap-1.5 px-3 py-1.5 text-xs font-semibold btn-primary"
                >
                  <Icon name="qr" class="w-3.5 h-3.5" />
                  Pair Device
                </button>
                <button
                  type="button"
                  onclick={() => startWebhookEdit(dev)}
                  class="px-2.5 py-1.5 text-xs font-medium btn-secondary"
                >
                  Webhook
                </button>
              </div>
            {:else}
              <div class="flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  onclick={() => appStore.selectDevice(dev.device_id)}
                  class={`px-2.5 py-1 text-xs font-semibold ${
                    isActive ? 'btn-primary' : 'btn-secondary'
                  }`}
                >
                  {isActive ? 'Active' : 'Set Active'}
                </button>
                <button
                  type="button"
                  onclick={() => void handleReconnect(dev)}
                  disabled={isBusy}
                  class="px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  Reconnect
                </button>
                <button
                  type="button"
                  onclick={() => startWebhookEdit(dev)}
                  class="px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  Webhook
                </button>
                <button
                  type="button"
                  onclick={() => void handleLogout(dev)}
                  disabled={isBusy}
                  class="px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  Logout
                </button>
              </div>
            {/if}

            <div class="flex items-center gap-1">
              {#if confirmDeleteId === dev.device_id}
                <button
                  type="button"
                  onclick={() => void handleDelete(dev)}
                  disabled={isBusy}
                  class="px-2 py-1 text-[11px] font-semibold btn-danger"
                >
                  Confirm
                </button>
                <button
                  type="button"
                  onclick={() => (confirmDeleteId = null)}
                  class="px-2 py-1 text-[11px] font-medium btn-secondary"
                >
                  Cancel
                </button>
              {:else}
                <button
                  type="button"
                  onclick={() => (confirmDeleteId = dev.device_id)}
                  class="px-2 py-1 text-xs font-medium btn-danger"
                >
                  Delete
                </button>
              {/if}
            </div>
          </div>
        </article>
      {/each}
    </div>
  {/if}

  <!-- Lower Workbench: Live Pairing & Per-Device Webhook Configuration -->
  {#if appStore.devices.length > 0}
    <section id="pairing-workbench" class="surface-card overflow-hidden">
      <div
        class="px-5 py-3.5 border-b flex flex-wrap items-center justify-between gap-3"
        style="border-color: var(--border-hairline);"
      >
        <div>
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Live Pairing &amp; Per-Device Webhook Configuration
          </h2>
          <p class="text-xs text-[var(--ink-secondary)] mt-0.5">
            Target slots:
            <span class="mono-data font-medium text-[var(--ink-primary)]">
              {pairingDevice?.device_id ?? '—'}
            </span>
            (pairing) &middot;
            <span class="mono-data font-medium text-[var(--ink-primary)]">
              {webhookDevice?.device_id ?? '—'}
            </span>
            (webhook)
          </p>
        </div>

        <div class="flex items-center gap-2">
          <label for="wb-wh-select" class="text-xs text-[var(--ink-secondary)]">Webhook slot:</label>
          <select
            id="wb-wh-select"
            value={webhookDevice?.device_id ?? ''}
            onchange={(e) => {
              const id = (e.currentTarget as HTMLSelectElement).value;
              webhookDeviceId = id || null;
            }}
            class="px-2.5 py-1 text-xs mono-data field-control"
          >
            {#each appStore.devices as d (d.device_id)}
              <option value={d.device_id}>{d.device_id}</option>
            {/each}
          </select>
        </div>
      </div>

      <div class="grid grid-cols-1 lg:grid-cols-12 divide-y lg:divide-y-0 lg:divide-x divide-[var(--border-hairline)]">
        <!-- Left: Device Pairing -->
        <div class="lg:col-span-5 p-5 space-y-4">
          <div class="flex flex-wrap items-center justify-between gap-2">
            <div>
              <h3 class="text-sm font-semibold text-[var(--ink-primary)]">Device Pairing</h3>
              <p class="text-xs text-[var(--ink-secondary)]">
                Slot: <span class="mono-data text-[var(--ink-primary)]">{pairingDevice?.device_id ?? 'None'}</span>
              </p>
            </div>

            <div
              class="inline-flex p-0.5 rounded-md border"
              style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
            >
              <button
                type="button"
                onclick={() => (pairMode = 'qr')}
                class="px-2.5 py-1 rounded text-xs font-medium transition-colors"
                style={pairMode === 'qr'
                  ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                  : 'color: var(--ink-secondary); border: 1px solid transparent;'}
              >
                QR Code
              </button>
              <button
                type="button"
                onclick={() => (pairMode = 'code')}
                class="px-2.5 py-1 rounded text-xs font-medium transition-colors"
                style={pairMode === 'code'
                  ? 'background-color: var(--bg-surface); color: var(--ink-primary); border: 1px solid var(--border-hairline); font-weight: 600;'
                  : 'color: var(--ink-secondary); border: 1px solid transparent;'}
              >
                8-Char Phone Code
              </button>
            </div>
          </div>

          {#if !pairingDevice}
            <div class="surface-inset p-6 text-center text-xs text-[var(--ink-secondary)]">
              Select or create a device slot to pair.
            </div>
          {:else if pairingDevice.is_logged_in}
            <div class="space-y-3">
              <div class="surface-inset p-4 flex flex-wrap items-center justify-between gap-3">
                <div class="min-w-0">
                  <div class="flex items-center gap-2 flex-wrap">
                    <span
                      class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                      style="background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);"
                    >
                      Paired
                    </span>
                    <span class="text-xs font-semibold text-[var(--ink-primary)]">
                      {pairingDevice.device_id} is linked
                    </span>
                  </div>
                  <div class="text-xs mono-data text-[var(--ink-secondary)] mt-1 truncate">
                    {pairingDevice.jid}
                  </div>
                  <div class="text-[11px] text-[var(--ink-muted)] mt-1">
                    Logout to Re-pair with a new QR or pairing code.
                  </div>
                </div>
                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    onclick={() => void handleInspectDeviceStatus(pairingDevice!)}
                    disabled={liveDiagLoading}
                    class="px-2.5 py-1.5 text-xs font-medium btn-secondary"
                  >
                    {liveDiagLoading ? 'Checking...' : 'Live Status'}
                  </button>
                  <button
                    type="button"
                    onclick={() => void handleLogout(pairingDevice!)}
                    disabled={busyId === pairingDevice.device_id}
                    class="px-2.5 py-1.5 text-xs font-medium btn-secondary"
                  >
                    Logout
                  </button>
                </div>
              </div>

              {#if liveDiag && liveDiag.device_id === pairingDevice.device_id}
                <div class="surface-inset p-3 text-xs space-y-1">
                  <div class="flex items-center justify-between">
                    <span class="text-[var(--ink-secondary)]">Connection</span>
                    <span class="mono-data font-medium text-[var(--ink-primary)]">
                      {liveDiag.is_connected ? 'connected' : 'disconnected'} / {liveDiag.is_logged_in ? 'logged_in' : 'unpaired'}
                    </span>
                  </div>
                  {#if liveDiag.ad_jid}
                    <div class="flex items-center justify-between gap-2">
                      <span class="text-[var(--ink-secondary)]">AD JID</span>
                      <span class="mono-data text-[var(--ink-primary)] truncate">{liveDiag.ad_jid}</span>
                    </div>
                  {/if}
                </div>
              {/if}

              <form onsubmit={handleUpdatePushName} class="surface-inset p-3.5 space-y-2">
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
                    class="flex-1 px-2.5 py-1.5 text-xs field-control"
                  />
                  <button
                    type="submit"
                    disabled={profileSaving || !profilePushName.trim()}
                    class="px-3 py-1.5 text-xs font-medium btn-secondary"
                  >
                    {profileSaving ? 'Saving...' : 'Save Name'}
                  </button>
                </div>
              </form>

              <form onsubmit={handleUploadAvatar} class="surface-inset p-3.5 space-y-2">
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
                    class="flex-1 min-w-[160px] text-xs text-[var(--ink-secondary)] file:mr-2 file:py-1 file:px-2.5 file:rounded-md file:border file:border-[var(--border-strong)] file:bg-[var(--bg-surface)] file:text-xs"
                  />
                  <button
                    type="submit"
                    disabled={avatarSaving || !avatarFile}
                    class="px-3 py-1.5 text-xs font-medium btn-secondary"
                  >
                    {avatarSaving ? 'Uploading...' : 'Set Avatar'}
                  </button>
                </div>
              </form>
            </div>
          {:else if pairMode === 'qr'}
            <div class="surface-inset p-4 flex flex-col sm:flex-row items-center gap-4">
              <div
                class="w-36 h-36 rounded-md border shrink-0 flex items-center justify-center overflow-hidden"
                style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
              >
                {#if qrLoading}
                  <Icon name="refresh" class="w-5 h-5 animate-spin text-[var(--ink-muted)]" />
                {:else if qrSrc}
                  <img src={qrSrc} alt="WhatsApp Pairing QR" class="w-full h-full object-contain p-1.5 bg-white" />
                {:else}
                  <span class="text-[11px] text-[var(--ink-muted)] px-2 text-center">
                    {qrError ? 'QR unavailable' : 'No QR'}
                  </span>
                {/if}
              </div>

              <div class="space-y-2 text-xs min-w-0 flex-1">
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
                    class="px-2 py-1 rounded border text-xs mono-data"
                    style="background-color: var(--bg-surface); border-color: var(--border-hairline);"
                  >
                    Expires in {countdown}s
                  </span>
                  <button
                    type="button"
                    onclick={() => void fetchQr(pairingDevice!.device_id)}
                    disabled={qrLoading}
                    class="px-2.5 py-1 text-xs font-medium btn-secondary"
                  >
                    Refresh QR
                  </button>
                </div>
              </div>
            </div>
          {:else}
            <form onsubmit={requestPairCode} class="surface-inset p-4 space-y-3">
              <div>
                <label for="inline-pair-phone" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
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
                    class="px-3 py-1.5 text-xs font-semibold btn-primary"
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
                  class="p-3 rounded-md border flex items-center justify-between"
                  style="background-color: var(--pine-soft); border-color: var(--pine-border);"
                >
                  <span class="text-lg mono-data font-bold tracking-widest" style="color: var(--pine-800);">
                    {formatPairCode(pairCode)}
                  </span>
                  <button
                    type="button"
                    onclick={async () => {
                      if (await copyToClipboard(pairCode)) {
                        appStore.notifyInfo('Copied pairing code');
                      }
                    }}
                    class="text-xs font-semibold inline-flex items-center gap-1"
                    style="color: var(--pine-700);"
                  >
                    <Icon name="copy" class="w-3.5 h-3.5" />
                    Copy
                  </button>
                </div>
              {/if}
            </form>
          {/if}
        </div>

        <!-- Right: Per-Device Webhook -->
        <div class="lg:col-span-7 p-5">
          {#if !webhookDevice}
            <div class="surface-inset p-6 text-center text-xs text-[var(--ink-secondary)]">
              Select a device slot to configure its webhook.
            </div>
          {:else}
            <form onsubmit={handleSaveWebhook} class="space-y-4">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <h3 class="text-sm font-semibold text-[var(--ink-primary)]">
                  Per-Device Webhook (<span class="mono-data">{webhookDevice.device_id}</span>)
                </h3>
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
                <div class="text-xs text-[var(--ink-secondary)] py-4">Loading webhook configuration...</div>
              {:else}
                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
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

                <div class="grid grid-cols-1 md:grid-cols-2 gap-4">
                  <div>
                    <div class="text-xs font-medium text-[var(--ink-primary)] mb-1.5">Event Filters</div>
                    <div class="grid grid-cols-2 gap-2">
                      {#each commonEvents as ev (ev)}
                        <label class="inline-flex items-center gap-1.5 text-xs mono-data text-[var(--ink-primary)] cursor-pointer">
                          <input
                            type="checkbox"
                            checked={whEventsList.includes(ev)}
                            onchange={() => toggleCommonEvent(ev)}
                            class="rounded accent-[#115E46]"
                          />
                          <span class="truncate">{ev}</span>
                        </label>
                      {/each}
                    </div>
                  </div>

                  <div>
                    <div class="flex items-center justify-between gap-2 mb-1.5">
                      <span class="text-xs font-medium text-[var(--ink-primary)]">Custom Headers</span>
                      <div class="flex items-center gap-2">
                        {#if whHeaderNames.length > 0 && !whClearHeaders}
                          <button
                            type="button"
                            onclick={() => {
                              whClearHeaders = true;
                              whHeaders = [{ key: '', value: '' }];
                            }}
                            class="text-[11px] font-medium"
                            style="color: var(--danger-text);"
                          >
                            Clear Saved
                          </button>
                        {:else if whClearHeaders}
                          <button
                            type="button"
                            onclick={() => (whClearHeaders = false)}
                            class="text-[11px] font-medium text-[var(--ink-secondary)]"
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
                          class="text-[11px] font-semibold"
                          style="color: var(--pine-600);"
                        >
                          + Add Header
                        </button>
                      </div>
                    </div>
                    {#if whClearHeaders}
                      <div
                        class="text-[11px] px-2 py-1 rounded border mb-1.5"
                        style="background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);"
                      >
                        Saved custom headers will be cleared on Save Webhook.
                      </div>
                    {:else if whHeaderNames.length > 0}
                      <div class="flex flex-wrap items-center gap-1 mb-1.5">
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
                  class="pt-3 border-t flex flex-wrap items-center justify-between gap-3"
                  style="border-color: var(--border-hairline);"
                >
                  <label class="inline-flex items-center gap-2 text-xs text-[var(--ink-primary)] cursor-pointer">
                    <input
                      type="checkbox"
                      bind:checked={whVerifyTls}
                      class="rounded accent-[#115E46]"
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
          {/if}
        </div>
      </div>
    </section>
  {/if}
</div>

{#if showCreate}
  <CreateDeviceModal
    onClose={() => (showCreate = false)}
    onCreated={() => void appStore.loadDevices()}
  />
{/if}
