<script lang="ts">
  import Sidebar from './components/Sidebar.svelte';
  import Header from './components/Header.svelte';
  import ToastContainer from './components/ToastContainer.svelte';
  import DevicesView from './views/DevicesView.svelte';
  import ChatsView from './views/ChatsView.svelte';
  import SendView from './views/SendView.svelte';
  import GroupsView from './views/GroupsView.svelte';
  import BlastView from './views/BlastView.svelte';
  import WebhooksView from './views/WebhooksView.svelte';
  import { appStore } from './lib/store.svelte';

  $effect(() => {
    void appStore.loadAppInfo();
    void appStore.loadDevices().then(() => {
      void appStore.connectWs();
    });

    return () => {
      appStore.closeWs();
    };
  });
</script>

<div class="min-h-screen flex" style="background-color: var(--bg-canvas); color: var(--ink-primary);">
  <Sidebar />

  <div class="flex-1 flex flex-col min-w-0">
    <Header />

    <main class="flex-1 px-4 py-5 lg:px-7 lg:py-6 overflow-y-auto">
      <div class="max-w-[1600px] w-full mx-auto">
        {#if appStore.activeTab === 'devices'}
          <DevicesView />
        {:else if appStore.activeTab === 'chats'}
          <ChatsView />
        {:else if appStore.activeTab === 'send'}
          <SendView />
        {:else if appStore.activeTab === 'groups'}
          <GroupsView />
        {:else if appStore.activeTab === 'blast'}
          <BlastView />
        {:else if appStore.activeTab === 'webhooks'}
          <WebhooksView />
        {/if}
      </div>
    </main>
  </div>
</div>

<ToastContainer />
