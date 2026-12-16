<script lang="ts">
  import Icon from './Icon.svelte';
  import { appStore } from '../lib/store.svelte';
</script>

{#if appStore.toasts.length > 0}
  <div class="fixed bottom-4 right-4 z-50 flex flex-col gap-2 max-w-sm w-full pointer-events-none px-4 sm:px-0">
    {#each appStore.toasts as toast (toast.id)}
      <div
        role="status"
        class="pointer-events-auto flex items-start gap-2.5 p-3 rounded-lg border popover-shadow"
        style={`background-color: var(--bg-surface); border-color: ${
          toast.kind === 'success'
            ? 'var(--ok-border)'
            : toast.kind === 'error'
              ? 'var(--danger-border)'
              : 'var(--border-strong)'
        };`}
      >
        <div
          class="mt-0.5 shrink-0"
          style={`color: ${
            toast.kind === 'success'
              ? 'var(--ok-text)'
              : toast.kind === 'error'
                ? 'var(--danger-text)'
                : 'var(--pine-600)'
          };`}
        >
          <Icon
            name={toast.kind === 'success' ? 'check' : toast.kind === 'error' ? 'alert' : 'activity'}
            class="w-4 h-4"
          />
        </div>
        <div class="min-w-0 flex-1">
          <div class="text-xs font-semibold text-[var(--ink-primary)]">{toast.title}</div>
          {#if toast.detail}
            <div class="text-xs text-[var(--ink-secondary)] mt-0.5 break-words">{toast.detail}</div>
          {/if}
        </div>
        <button
          type="button"
          onclick={() => appStore.dismissToast(toast.id)}
          class="text-[var(--ink-muted)] hover:text-[var(--ink-primary)] p-0.5 rounded"
          aria-label="Dismiss notification"
        >
          <Icon name="x" class="w-3.5 h-3.5" />
        </button>
      </div>
    {/each}
  </div>
{/if}
