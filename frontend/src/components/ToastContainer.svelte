<script lang="ts">
  import Icon from './Icon.svelte';
  import { appStore } from '../lib/store.svelte';
</script>

{#if appStore.toasts.length > 0}
  <div class="fixed bottom-4 left-4 right-4 sm:left-auto sm:right-4 z-50 flex flex-col gap-2 sm:max-w-sm sm:w-full pointer-events-none">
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
                : 'var(--pine-ink)'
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
          class="w-7 h-7 flex items-center justify-center shrink-0 text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] rounded-md transition-colors"
          aria-label="Dismiss notification"
        >
          <Icon name="x" class="w-3.5 h-3.5" />
        </button>
      </div>
    {/each}
  </div>
{/if}
