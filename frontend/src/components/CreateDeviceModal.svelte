<script lang="ts">
  import Icon from './Icon.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';

  let {
    onClose,
    onCreated,
  }: {
    onClose: () => void;
    onCreated: () => void;
  } = $props();

  let deviceId = $state('');
  let displayName = $state('');
  let webhookUrl = $state('');
  let webhookSecret = $state('');
  let webhookEvents = $state('');
  let submitting = $state(false);
  let error = $state('');

  $effect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') onClose();
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });

  async function handleSubmit(e: SubmitEvent) {
    e.preventDefault();
    submitting = true;
    error = '';

    const events = webhookEvents
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);

    try {
      const created = await api.createDevice({
        device_id: deviceId.trim() || undefined,
        display_name: displayName.trim() || undefined,
        webhook_url: webhookUrl.trim() || undefined,
        webhook_secret: webhookSecret.trim() || undefined,
        webhook_events: events.length > 0 ? events : undefined,
      });
      appStore.notifySuccess('Device slot created', created.device_id);
      appStore.selectDevice(created.device_id);
      onCreated();
      onClose();
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      submitting = false;
    }
  }
</script>

<div class="fixed inset-0 z-50 flex items-center justify-center p-4">
  <button
    type="button"
    onclick={onClose}
    class="fixed inset-0 cursor-default"
    style="background-color: rgba(17, 20, 18, 0.48);"
    aria-label="Close modal backdrop"
  ></button>

  <div
    role="dialog"
    aria-modal="true"
    aria-labelledby="create-device-title"
    class="relative z-10 surface-card popover-shadow max-w-md w-full overflow-hidden"
  >
    <div
      class="px-5 py-4 border-b flex items-center justify-between"
      style="border-color: var(--border-hairline);"
    >
      <div>
        <h2 id="create-device-title" class="text-[15px] font-semibold text-[var(--ink-primary)]">
          New Device Slot
        </h2>
        <p class="text-xs text-[var(--ink-secondary)] mt-0.5">
          Register an isolated multi-device SQLite session
        </p>
      </div>
      <button
        type="button"
        onclick={onClose}
        class="w-9 h-9 sm:w-8 sm:h-8 flex items-center justify-center rounded-md text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors shrink-0"
        aria-label="Close modal"
      >
        <Icon name="x" class="w-4 h-4" />
      </button>
    </div>

    <form onsubmit={handleSubmit} class="p-5 space-y-3.5">
      <div>
        <label for="new-device-id" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
          Device ID <span class="text-[var(--ink-muted)] font-normal">(optional, auto-generated if blank)</span>
        </label>
        <input
          id="new-device-id"
          type="text"
          bind:value={deviceId}
          pattern="[a-zA-Z0-9._-]&#123;1,64&#125;"
          placeholder="sales-eu"
          class="w-full px-3 py-2 text-[13px] mono-data field-control"
        />
        <p class="text-[11px] text-[var(--ink-muted)] mt-1">
          Allowed: letters, numbers, period, underscore, hyphen (1-64 chars)
        </p>
      </div>

      <div>
        <label for="new-display-name" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
          Display Name
        </label>
        <input
          id="new-display-name"
          type="text"
          bind:value={displayName}
          placeholder="Acme Sales EU"
          class="w-full px-3 py-2 text-[13px] field-control"
        />
      </div>

      <div class="pt-3 border-t space-y-3" style="border-color: var(--border-hairline);">
        <div class="text-xs font-semibold text-[var(--ink-secondary)]">
          Optional Per-Device Webhook
        </div>

        <div>
          <label for="new-wh-url" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
            Webhook URL
          </label>
          <input
            id="new-wh-url"
            type="url"
            bind:value={webhookUrl}
            placeholder="https://hooks.example.com/whatsapp"
            class="w-full px-3 py-2 text-[13px] mono-data field-control"
          />
        </div>

        <div class="grid grid-cols-1 sm:grid-cols-2 gap-3">
          <div>
            <label for="new-wh-secret" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              HMAC Secret
            </label>
            <input
              id="new-wh-secret"
              type="password"
              bind:value={webhookSecret}
              placeholder="Optional signing secret"
              class="w-full px-3 py-2 text-[13px] field-control"
            />
          </div>
          <div>
            <label for="new-wh-events" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
              Events (comma list)
            </label>
            <input
              id="new-wh-events"
              type="text"
              bind:value={webhookEvents}
              placeholder="message,message.ack"
              class="w-full px-3 py-2 text-[13px] mono-data field-control"
            />
          </div>
        </div>
      </div>

      {#if error}
        <div
          class="p-3 rounded-md border text-xs"
          style="background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);"
        >
          {error}
        </div>
      {/if}

      <div class="flex items-center justify-end gap-2 pt-2">
        <button
          type="button"
          onclick={onClose}
          class="px-3.5 py-2 text-xs font-medium btn-secondary"
        >
          Cancel
        </button>
        <button
          type="submit"
          disabled={submitting}
          class="px-4 py-2 text-xs font-semibold btn-primary"
        >
          {submitting ? 'Creating...' : 'Create Device Slot'}
        </button>
      </div>
    </form>
  </div>
</div>
