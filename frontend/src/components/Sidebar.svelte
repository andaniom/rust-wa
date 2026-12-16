<script lang="ts">
  import Icon, { type IconName } from './Icon.svelte';
  import { appStore } from '../lib/store.svelte';
  import type { NavTab } from '../lib/types';

  const navItems: Array<{ id: NavTab; label: string; icon: IconName }> = [
    { id: 'devices', label: 'Devices', icon: 'devices' },
    { id: 'chats', label: 'Chats', icon: 'chats' },
    { id: 'send', label: 'Send Studio', icon: 'send' },
    { id: 'groups', label: 'Groups & Directory', icon: 'groups' },
    { id: 'blast', label: 'Blast & Schedules', icon: 'blast' },
    { id: 'webhooks', label: 'Webhooks & Stream', icon: 'activity' },
  ];

  $effect(() => {
    if (!appStore.mobileNavOpen) return;
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        appStore.setMobileNavOpen(false);
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });
</script>

{#snippet railContent(isMobile: boolean)}
  <div class="flex flex-col h-full">
    <!-- Brand Identity -->
    <div
      class="h-14 px-4 flex items-center justify-between gap-2.5 border-b shrink-0"
      style="border-color: var(--border-hairline);"
    >
      <div class="flex items-center gap-2.5 min-w-0">
        <div
          class="w-7 h-7 rounded-md flex items-center justify-center mono-data text-xs font-semibold text-white shrink-0"
          style="background-color: var(--pine-600);"
        >
          rw
        </div>
        <div class="min-w-0 leading-tight">
          <div class="text-sm font-bold text-[var(--ink-primary)] truncate">rust-wa</div>
          <div class="text-[11px] text-[var(--ink-secondary)] truncate">Operations Console</div>
        </div>
      </div>

      {#if isMobile}
        <button
          type="button"
          onclick={() => appStore.setMobileNavOpen(false)}
          class="w-9 h-9 flex items-center justify-center rounded-md text-[var(--ink-secondary)] hover:text-[var(--ink-primary)] hover:bg-[var(--bg-hover)] transition-colors shrink-0"
          aria-label="Close navigation menu"
        >
          <Icon name="x" class="w-4 h-4" />
        </button>
      {/if}
    </div>

    <!-- Primary Navigation -->
    <nav class="flex-1 px-3 py-4 space-y-1 overflow-y-auto" aria-label="Primary Navigation">
      {#each navItems as item (item.id)}
        {@const active = appStore.activeTab === item.id}
        <button
          type="button"
          onclick={() => appStore.setTab(item.id)}
          aria-current={active ? 'page' : undefined}
          class={`w-full min-h-9 lg:min-h-0 flex items-center gap-2.5 px-3 py-2 rounded-md text-left text-[13px] transition-colors border ${
            active
              ? ''
              : 'hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)]'
          }`}
          style={active
            ? 'background-color: var(--bg-surface); border-color: var(--pine-border); color: var(--pine-ink); font-weight: 600;'
            : 'background-color: transparent; border-color: transparent; color: var(--ink-secondary); font-weight: 500;'}
        >
          <Icon
            name={item.icon}
            class="w-4 h-4 shrink-0"
          />
          <span class="truncate flex-1">{item.label}</span>
          {#if item.id === 'devices' && appStore.devices.length > 0}
            <span
              class="px-1.5 py-0.5 rounded-full text-[11px] leading-none mono-data font-medium"
              style={active
                ? 'background-color: var(--pine-soft); color: var(--pine-ink);'
                : 'background-color: var(--bg-hover); color: var(--ink-secondary);'}
            >
              {appStore.devices.length}
            </span>
          {:else if item.id === 'webhooks' && appStore.wsEvents.length > 0}
            <span
              class="px-1.5 py-0.5 rounded-full text-[11px] leading-none mono-data font-medium"
              style={active
                ? 'background-color: var(--pine-soft); color: var(--pine-ink);'
                : 'background-color: var(--bg-hover); color: var(--ink-secondary);'}
            >
              {appStore.wsEvents.length}
            </span>
          {:else if active}
            <span
              class="w-1.5 h-1.5 rounded-full shrink-0"
              style="background-color: var(--pine-accent);"
            ></span>
          {/if}
        </button>
      {/each}
    </nav>

    <!-- API Spec & Runtime Footer -->
    <div
      class="p-3 border-t space-y-1.5 shrink-0"
      style="border-color: var(--border-hairline);"
    >
      <a
        href="/swagger-ui"
        target="_blank"
        rel="noopener noreferrer"
        class="flex items-center justify-between px-2.5 py-1.5 rounded-md text-xs text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] transition-colors"
      >
        <span class="flex items-center gap-2">
          <Icon name="swagger" class="w-3.5 h-3.5" />
          Swagger UI
        </span>
        <span class="text-[11px] mono-data text-[var(--ink-muted)]">/swagger-ui</span>
      </a>
      <a
        href="/openapi.json"
        target="_blank"
        rel="noopener noreferrer"
        class="flex items-center justify-between px-2.5 py-1.5 rounded-md text-xs text-[var(--ink-secondary)] hover:bg-[var(--bg-hover)] hover:text-[var(--ink-primary)] transition-colors"
      >
        <span class="flex items-center gap-2">
          <Icon name="external" class="w-3.5 h-3.5" />
          OpenAPI 3.1
        </span>
        <span class="text-[11px] mono-data text-[var(--ink-muted)]">.json</span>
      </a>

      <div
        class="pt-2 mt-1 border-t px-2.5 flex items-center justify-between gap-2 text-[11px] mono-data"
        style="border-color: var(--border-hairline); color: var(--ink-muted);"
      >
        <span class="shrink-0">{appStore.appInfo?.version ? `v${appStore.appInfo.version}` : 'gateway'}</span>
        <span class="truncate" style="color: var(--pine-ink);">
          {appStore.activeDeviceId ? appStore.activeDeviceId : 'no-slot'}
        </span>
      </div>
    </div>
  </div>
{/snippet}

<!-- Desktop 232px Left Navigation Rail -->
<aside
  class="hidden lg:flex w-[232px] shrink-0 flex-col border-r h-screen sticky top-0"
  style="background-color: var(--bg-chrome); border-color: var(--border-hairline);"
>
  {@render railContent(false)}
</aside>

<!-- Mobile Slide-Over Drawer (< 1024px) -->
{#if appStore.mobileNavOpen}
  <div class="fixed inset-0 z-50 lg:hidden flex">
    <button
      type="button"
      class="fixed inset-0 cursor-default"
      style="background-color: rgba(17, 20, 18, 0.48);"
      onclick={() => appStore.setMobileNavOpen(false)}
      aria-label="Close navigation backdrop"
    ></button>
    <div
      role="dialog"
      aria-modal="true"
      class="relative z-10 w-[232px] max-w-[85vw] h-full border-r flex flex-col popover-shadow"
      style="background-color: var(--bg-chrome); border-color: var(--border-hairline);"
      aria-label="Mobile Navigation"
    >
      {@render railContent(true)}
    </div>
  </div>
{/if}
