<script lang="ts">
  import Icon from '../components/Icon.svelte';
  import { api } from '../lib/api';
  import { appStore } from '../lib/store.svelte';
  import { copyToClipboard, disappearingLabel, formatTime } from '../lib/format';
  import type {
    AvatarResult,
    BusinessProfileResult,
    ContactEntry,
    GroupInfo,
    GroupParticipant,
    JoinRequestEntry,
    NewsletterInfoResult,
    NewsletterMessageResult,
    PhoneCheckResult,
    PrivacySettingsResult,
    UserInfoResult,
  } from '../lib/types';

  let subTab = $state<'groups' | 'directory'>('groups');

  // Groups state
  let groups = $state<GroupInfo[]>([]);
  let loading = $state(false);
  let search = $state('');
  let selectedGroup = $state<GroupInfo | null>(null);
  let participants = $state<GroupParticipant[]>([]);
  let joinRequests = $state<JoinRequestEntry[]>([]);
  let inviteLink = $state('');

  // Inline group edits
  let editName = $state('');
  let editTopic = $state('');
  let addPhonesInput = $state('');
  let groupPhotoFile = $state<File | null>(null);
  let groupPhotoInputEl = $state<HTMLInputElement | null>(null);
  let groupPhotoSaving = $state(false);

  // Create group modal
  let showCreateModal = $state(false);
  let newTitle = $state('');
  let newParticipants = $state('');

  // Join by link modal
  let showJoinModal = $state(false);
  let joinLinkInput = $state('');
  let linkPreview = $state<GroupInfo | null>(null);

  // Directory & Phone Check state
  let checkPhoneInput = $state('');
  let checkLoading = $state(false);
  let checkResults = $state<PhoneCheckResult[]>([]);
  let inspectedUser = $state<UserInfoResult | null>(null);
  let inspectedAvatar = $state<AvatarResult | null>(null);
  let inspectedBiz = $state<BusinessProfileResult | null>(null);
  let subscribingPresence = $state(false);

  // Contacts Detailed
  let contactsSearch = $state('');
  let contacts = $state<ContactEntry[]>([]);
  let contactsLoading = $state(false);

  // Privacy & Blocklist
  let privacy = $state<PrivacySettingsResult | null>(null);
  let privacyLoading = $state(false);
  let blocklist = $state<string[]>([]);
  let blockPhoneInput = $state('');

  // Newsletters / Channels
  let newsletters = $state<NewsletterInfoResult[]>([]);
  let newslettersLoading = $state(false);
  let nlLookupInput = $state('');
  let nlLookupMode = $state<'newsletter_id' | 'invite'>('newsletter_id');
  let selectedNewsletter = $state<NewsletterInfoResult | null>(null);
  let nlMessages = $state<NewsletterMessageResult[]>([]);
  let nlMessagesLoading = $state(false);

  $effect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (e.key === 'Escape') {
        showCreateModal = false;
        showJoinModal = false;
      }
    }
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });

  async function loadGroups() {
    const devId = appStore.activeDeviceId;
    if (!devId) {
      groups = [];
      selectedGroup = null;
      return;
    }
    loading = true;
    try {
      const res = await api.listMyGroups(devId, {
        search: search.trim() || undefined,
        limit: 100,
        participants: true,
      });
      groups = res.data;
      if (selectedGroup) {
        const updated = res.data.find((g) => g.jid === selectedGroup?.jid);
        if (updated) {
          selectGroup(updated);
        }
      } else if (res.data.length > 0) {
        selectGroup(res.data[0]);
      }
    } catch (err) {
      appStore.notifyError('Failed to load groups', err instanceof Error ? err.message : String(err));
    } finally {
      loading = false;
    }
  }

  function selectGroup(group: GroupInfo) {
    const isDifferentGroup = selectedGroup?.jid !== group.jid;
    selectedGroup = group;
    editName = group.name || '';
    editTopic = group.topic || '';
    if (isDifferentGroup) {
      inviteLink = '';
      joinRequests = [];
      participants = [];
      groupPhotoFile = null;
      if (groupPhotoInputEl) groupPhotoInputEl.value = '';
    } else if (group.participants) {
      participants = group.participants;
    }
    void loadGroupDetails(group.jid);
  }

  async function handleSetGroupPhoto(clearPhoto = false) {
    const devId = appStore.activeDeviceId;
    const g = selectedGroup;
    if (!devId || !g) return;
    if (!clearPhoto && !groupPhotoFile) return;
    groupPhotoSaving = true;
    try {
      const fd = new FormData();
      fd.set('group_id', g.jid);
      if (!clearPhoto && groupPhotoFile) {
        fd.set('photo', groupPhotoFile);
      }
      await api.setGroupPhoto(devId, fd);
      appStore.notifySuccess(clearPhoto ? 'Group photo cleared' : 'Group photo updated');
      groupPhotoFile = null;
      if (groupPhotoInputEl) groupPhotoInputEl.value = '';
      await loadGroupDetails(g.jid);
    } catch (err) {
      appStore.notifyError('Group photo failed', err instanceof Error ? err.message : String(err));
    } finally {
      groupPhotoSaving = false;
    }
  }

  async function loadGroupDetails(groupJid: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    try {
      const [infoRes, partRes, reqRes] = await Promise.allSettled([
        api.getGroupInfo(devId, groupJid),
        api.getGroupParticipants(devId, groupJid),
        api.getGroupRequests(devId, groupJid),
      ]);
      if (selectedGroup?.jid !== groupJid) return;
      if (infoRes.status === 'fulfilled') {
        selectedGroup = infoRes.value;
        editName = infoRes.value.name || '';
        editTopic = infoRes.value.topic || '';
      }
      if (partRes.status === 'fulfilled') {
        participants = partRes.value.data;
      }
      if (reqRes.status === 'fulfilled') {
        joinRequests = reqRes.value.data;
      } else {
        joinRequests = [];
      }
    } catch {
      // Partial failures handled via Promise.allSettled
    }
  }

  async function handleCreateGroup(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    const list = newParticipants
      .split(/[\n,]+/)
      .map((s) => s.trim())
      .filter(Boolean);
    try {
      const created = await api.createGroup(devId, newTitle.trim(), list);
      appStore.notifySuccess('Group created', created.name);
      showCreateModal = false;
      newTitle = '';
      newParticipants = '';
      await loadGroups();
      selectGroup(created);
    } catch (err) {
      appStore.notifyError('Create group failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function handleInspectLink() {
    const devId = appStore.activeDeviceId;
    if (!devId || !joinLinkInput.trim()) return;
    try {
      linkPreview = await api.groupInfoFromLink(devId, joinLinkInput.trim());
    } catch (err) {
      appStore.notifyError('Failed to inspect link', err instanceof Error ? err.message : String(err));
    }
  }

  async function handleJoinLink(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId || !joinLinkInput.trim()) return;
    try {
      await api.joinGroupWithLink(devId, joinLinkInput.trim());
      appStore.notifySuccess('Joined group');
      showJoinModal = false;
      joinLinkInput = '';
      linkPreview = null;
      await loadGroups();
    } catch (err) {
      appStore.notifyError('Join failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function handleExportCsv() {
    const devId = appStore.activeDeviceId;
    const g = selectedGroup;
    if (!devId || !g) return;
    try {
      const blob = await api.exportGroupParticipantsCsv(devId, g.jid);
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = `${g.jid.replace(/[^a-zA-Z0-9_-]/g, '_')}-participants.csv`;
      a.click();
      URL.revokeObjectURL(url);
    } catch (err) {
      appStore.notifyError('CSV export failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function fetchInviteLink(reset = false) {
    const devId = appStore.activeDeviceId;
    const g = selectedGroup;
    if (!devId || !g) return;
    try {
      const res = await api.getGroupInviteLink(devId, g.jid, reset);
      inviteLink = typeof res === 'string' ? res : res.invite_link || res.link || '';
      if (reset) appStore.notifySuccess('Invite link reset');
    } catch (err) {
      appStore.notifyError('Invite link error', err instanceof Error ? err.message : String(err));
    }
  }

  async function mutateMember(action: 'add' | 'remove' | 'promote' | 'demote', jids: string[]) {
    const devId = appStore.activeDeviceId;
    const g = selectedGroup;
    if (!devId || !g || jids.length === 0) return;
    try {
      await api.mutateGroupParticipants(devId, action, g.jid, jids);
      appStore.notifySuccess(`Participants ${action} succeeded`);
      if (action === 'add') addPhonesInput = '';
      await loadGroupDetails(g.jid);
    } catch (err) {
      appStore.notifyError('Participant action failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function resolveRequest(jid: string, approve: boolean) {
    const devId = appStore.activeDeviceId;
    const g = selectedGroup;
    if (!devId || !g) return;
    try {
      await api.resolveGroupRequests(devId, g.jid, [jid], approve);
      appStore.notifySuccess(approve ? 'Request approved' : 'Request rejected');
      await loadGroupDetails(g.jid);
    } catch (err) {
      appStore.notifyError('Request resolution failed', err instanceof Error ? err.message : String(err));
    }
  }

  // Directory & Channels handlers
  async function handlePhoneCheck(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId || !checkPhoneInput.trim()) return;
    const phones = checkPhoneInput
      .split(',')
      .map((s) => s.trim())
      .filter(Boolean);
    if (phones.length === 0) return;

    checkLoading = true;
    inspectedUser = null;
    inspectedAvatar = null;
    inspectedBiz = null;
    try {
      checkResults = await api.checkPhones(devId, phones);
    } catch (err) {
      appStore.notifyError('Phone check failed', err instanceof Error ? err.message : String(err));
    } finally {
      checkLoading = false;
    }
  }

  async function handleInspectUser(phoneOrJid: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    inspectedAvatar = null;
    inspectedBiz = null;
    try {
      const [infoRes, avatarRes, bizRes] = await Promise.allSettled([
        api.getUserInfo(devId, phoneOrJid),
        api.getUserAvatar(devId, phoneOrJid, true, false),
        api.getBusinessProfile(devId, phoneOrJid),
      ]);
      if (infoRes.status === 'fulfilled') {
        inspectedUser = infoRes.value;
      } else {
        throw infoRes.reason;
      }
      if (avatarRes.status === 'fulfilled') {
        inspectedAvatar = avatarRes.value;
      }
      if (bizRes.status === 'fulfilled') {
        inspectedBiz = bizRes.value;
      }
    } catch (err) {
      appStore.notifyError('User lookup failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function handleSubscribePresence(phoneOrJid: string) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    subscribingPresence = true;
    try {
      await api.subscribePresence(devId, phoneOrJid);
      appStore.notifySuccess('Subscribed to presence', phoneOrJid);
    } catch (err) {
      appStore.notifyError(
        'Presence subscribe failed',
        err instanceof Error ? err.message : String(err),
      );
    } finally {
      subscribingPresence = false;
    }
  }

  async function loadContactsDetailed() {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    contactsLoading = true;
    try {
      const q = contactsSearch.trim();
      const res = q
        ? await api.getMyContactsDetailed(devId, { search: q, limit: 100 })
        : await api.listContacts(devId, { limit: 100 });
      contacts = res.data;
    } catch (err) {
      appStore.notifyError('Failed to load contacts', err instanceof Error ? err.message : String(err));
    } finally {
      contactsLoading = false;
    }
  }

  async function loadPrivacyAndBlocklist() {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    privacyLoading = true;
    try {
      const [privRes, blockRes] = await Promise.allSettled([
        api.getMyPrivacy(devId),
        api.getMyBlocklist(devId, { limit: 100 }),
      ]);
      if (privRes.status === 'fulfilled') privacy = privRes.value;
      if (blockRes.status === 'fulfilled') blocklist = blockRes.value.data;
    } finally {
      privacyLoading = false;
    }
  }

  async function handleBlockToggle(targetPhone: string, block: boolean) {
    const devId = appStore.activeDeviceId;
    if (!devId || !targetPhone.trim()) return;
    try {
      if (block) {
        await api.blockUser(devId, targetPhone.trim());
        blockPhoneInput = '';
        appStore.notifySuccess('User blocked');
      } else {
        await api.unblockUser(devId, targetPhone.trim());
        appStore.notifySuccess('User unblocked');
      }
      await loadPrivacyAndBlocklist();
    } catch (err) {
      appStore.notifyError('Blocklist update failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function loadNewsletters() {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    newslettersLoading = true;
    try {
      const res = await api.listMyNewsletters(devId, { limit: 50 });
      newsletters = res.data;
      if (res.data.length > 0 && !selectedNewsletter) {
        void selectNewsletter(res.data[0]);
      }
    } catch (err) {
      appStore.notifyError('Failed to load newsletters', err instanceof Error ? err.message : String(err));
    } finally {
      newslettersLoading = false;
    }
  }

  async function selectNewsletter(nl: NewsletterInfoResult) {
    const devId = appStore.activeDeviceId;
    selectedNewsletter = nl;
    if (!devId) return;
    nlMessagesLoading = true;
    try {
      nlMessages = await api.getNewsletterMessages(devId, {
        newsletter_id: nl.jid,
        count: 20,
      });
    } catch (err) {
      nlMessages = [];
      appStore.notifyError('Failed to load channel messages', err instanceof Error ? err.message : String(err));
    } finally {
      nlMessagesLoading = false;
    }
  }

  async function handleLookupNewsletter(e: SubmitEvent) {
    e.preventDefault();
    const devId = appStore.activeDeviceId;
    if (!devId || !nlLookupInput.trim()) return;
    try {
      const info = await api.getNewsletterInfo(
        devId,
        nlLookupMode === 'newsletter_id'
          ? { newsletter_id: nlLookupInput.trim() }
          : { invite: nlLookupInput.trim() },
      );
      await selectNewsletter(info);
    } catch (err) {
      appStore.notifyError('Channel lookup failed', err instanceof Error ? err.message : String(err));
    }
  }

  async function handleFollowNewsletter(jid: string, follow: boolean) {
    const devId = appStore.activeDeviceId;
    if (!devId) return;
    try {
      if (follow) {
        await api.followNewsletter(devId, jid);
        appStore.notifySuccess('Followed channel');
      } else {
        await api.unfollowNewsletter(devId, jid);
        appStore.notifySuccess('Unfollowed channel');
      }
      await loadNewsletters();
    } catch (err) {
      appStore.notifyError('Channel action failed', err instanceof Error ? err.message : String(err));
    }
  }

  let lastLoadedDeviceId = '';
  let lastLoadedDirectoryKey = '';

  $effect(() => {
    const devId = appStore.activeDeviceId ?? '';
    if (devId !== lastLoadedDeviceId) {
      lastLoadedDeviceId = devId;
      selectedGroup = null;
      selectedNewsletter = null;
      nlMessages = [];
      checkResults = [];
      inspectedUser = null;
      inspectedAvatar = null;
      inspectedBiz = null;
      void loadGroups();
    }
  });

  $effect(() => {
    const devId = appStore.activeDeviceId ?? '';
    if (subTab === 'directory' && devId) {
      const key = `${devId}:directory`;
      if (key !== lastLoadedDirectoryKey) {
        lastLoadedDirectoryKey = key;
        void loadContactsDetailed();
        void loadPrivacyAndBlocklist();
        void loadNewsletters();
      }
    } else if (!devId) {
      lastLoadedDirectoryKey = '';
    }
  });
</script>

<div class="space-y-5">
  <!-- Header & Sub-tab Switcher -->
  <div class="flex flex-wrap items-center justify-between gap-3">
    <div>
      <h1 class="text-xl font-semibold tracking-tight text-[var(--ink-primary)]">
        Groups, Directory &amp; Channels
      </h1>
      <p class="text-[13px] text-[var(--ink-secondary)] mt-0.5">
        Manage group rosters, join requests, phone checks, detailed contacts, privacy, and newsletters.
      </p>
    </div>

    <div class="flex flex-wrap items-center gap-2">
      <div
        class="inline-flex p-1 rounded-md border"
        style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
      >
        <button
          type="button"
          onclick={() => (subTab = 'groups')}
          class="px-3 py-1 rounded text-xs font-medium transition-colors"
          style={subTab === 'groups'
            ? 'background-color: var(--bg-surface); color: var(--pine-600); border: 1px solid var(--border-hairline); font-weight: 600;'
            : 'color: var(--ink-secondary); border: 1px solid transparent;'}
        >
          Groups &amp; Roster
        </button>
        <button
          type="button"
          onclick={() => (subTab = 'directory')}
          class="px-3 py-1 rounded text-xs font-medium transition-colors"
          style={subTab === 'directory'
            ? 'background-color: var(--bg-surface); color: var(--pine-600); border: 1px solid var(--border-hairline); font-weight: 600;'
            : 'color: var(--ink-secondary); border: 1px solid transparent;'}
        >
          Directory &amp; Channels
        </button>
      </div>

      <button
        type="button"
        onclick={() => {
          if (subTab === 'groups') {
            void loadGroups();
          } else {
            void loadContactsDetailed();
            void loadPrivacyAndBlocklist();
            void loadNewsletters();
          }
        }}
        disabled={!appStore.activeDeviceId}
        class="inline-flex items-center gap-1.5 px-3 py-1.5 text-xs font-medium btn-secondary"
      >
        <Icon name="refresh" class={`w-3.5 h-3.5 ${loading || contactsLoading || newslettersLoading ? 'animate-spin' : ''}`} />
        Refresh
      </button>
    </div>
  </div>

  {#if !appStore.activeDeviceId}
    <div class="surface-card p-10 text-center space-y-2">
      <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">No Active Device Selected</h2>
      <p class="text-[13px] text-[var(--ink-secondary)]">
        Select a paired device slot in the top strip to administer groups, contacts, and channels.
      </p>
    </div>
  {:else if subTab === 'groups'}
    <div class="space-y-4">
      <!-- Top Group Actions -->
      <div class="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onclick={() => (showCreateModal = true)}
          class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-semibold btn-primary"
        >
          <Icon name="plus" class="w-3.5 h-3.5" />
          Create Group
        </button>
        <button
          type="button"
          onclick={() => (showJoinModal = true)}
          class="inline-flex items-center gap-1.5 px-3.5 py-1.5 text-xs font-medium btn-secondary"
        >
          <Icon name="link" class="w-3.5 h-3.5" />
          Join / Inspect Invite Link
        </button>
      </div>

      <div class="grid grid-cols-1 lg:grid-cols-12 gap-4 items-start">
        <!-- Group List -->
        <div class="lg:col-span-4 surface-card flex flex-col max-h-[72vh]">
          <div class="p-3 border-b" style="border-color: var(--border-hairline);">
            <div class="relative">
              <Icon name="search" class="w-3.5 h-3.5 text-[var(--ink-muted)] absolute left-2.5 top-1/2 -translate-y-1/2" />
              <input
                type="text"
                bind:value={search}
                onkeydown={(e) => e.key === 'Enter' && void loadGroups()}
                placeholder="Search joined groups..."
                class="w-full pl-8 pr-3 py-1.5 text-xs field-control"
              />
            </div>
          </div>

          <div class="flex-1 overflow-y-auto divide-y divide-[var(--border-hairline)]">
            {#if groups.length === 0}
              <div class="p-8 text-center text-xs text-[var(--ink-secondary)]">
                {loading ? 'Loading groups...' : 'No joined groups found for this slot.'}
              </div>
            {:else}
              {#each groups as group (group.jid)}
                {@const active = selectedGroup?.jid === group.jid}
                <button
                  type="button"
                  onclick={() => selectGroup(group)}
                  class="w-full px-4 py-3 text-left transition-colors"
                  style={active ? 'background-color: var(--pine-soft);' : ''}
                >
                  <div class="text-[13px] font-semibold text-[var(--ink-primary)] truncate">
                    {group.name || group.jid}
                  </div>
                  <div class="text-[11px] mono-data text-[var(--ink-muted)] truncate mt-0.5">
                    {group.jid}
                  </div>
                  <div class="flex flex-wrap items-center gap-1.5 mt-1.5 text-[11px] text-[var(--ink-secondary)] tabular-nums">
                    <span>{group.participant_count ?? group.participants?.length ?? 0} members</span>
                    {#if group.is_locked}
                      <span
                        class="px-1.5 py-0.2 rounded border"
                        style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
                      >
                        Locked
                      </span>
                    {/if}
                    {#if group.is_announce}
                      <span
                        class="px-1.5 py-0.2 rounded border"
                        style="background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);"
                      >
                        Announce
                      </span>
                    {/if}
                    {#if group.is_ephemeral}
                      <span
                        class="px-1.5 py-0.2 rounded border"
                        style="background-color: var(--bg-inset); border-color: var(--border-hairline);"
                      >
                        {disappearingLabel(group.ephemeral_expiration)}
                      </span>
                    {/if}
                  </div>
                </button>
              {/each}
            {/if}
          </div>
        </div>

        <!-- Group Detail & Roster -->
        <div class="lg:col-span-8 space-y-4">
          {#if !selectedGroup}
            <div class="surface-card p-10 text-center text-xs text-[var(--ink-secondary)]">
              Select a group from the left list to inspect settings, participants, join requests, and invite links.
            </div>
          {:else}
            {@const g = selectedGroup}
            <div class="surface-card p-5 space-y-4">
              <div class="flex flex-wrap items-start justify-between gap-3">
                <div class="min-w-0">
                  <h2 class="text-base font-semibold text-[var(--ink-primary)]">{g.name || 'Unnamed Group'}</h2>
                  <div class="text-xs mono-data text-[var(--ink-secondary)] mt-0.5">
                    {g.jid} &middot; {g.participant_count ?? participants.length} members
                    {#if g.is_ephemeral}
                      &middot; Ephemeral: {disappearingLabel(g.ephemeral_expiration)}
                    {/if}
                  </div>
                </div>

                <div class="flex flex-wrap items-center gap-1.5">
                  <button
                    type="button"
                    onclick={async () => {
                      try {
                        await api.setGroupLocked(appStore.activeDeviceId!, g.jid, !g.is_locked);
                        appStore.notifySuccess(g.is_locked ? 'Group unlocked' : 'Group locked');
                        await loadGroups();
                      } catch (err) {
                        appStore.notifyError('Toggle failed', err instanceof Error ? err.message : String(err));
                      }
                    }}
                    class="px-2.5 py-1 text-xs font-medium rounded-md border"
                    style={g.is_locked
                      ? 'background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-700);'
                      : 'background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);'}
                  >
                    Group Lock: {g.is_locked ? 'ON' : 'OFF'}
                  </button>

                  <button
                    type="button"
                    onclick={async () => {
                      try {
                        await api.setGroupAnnounce(appStore.activeDeviceId!, g.jid, !g.is_announce);
                        appStore.notifySuccess('Announcement mode updated');
                        await loadGroups();
                      } catch (err) {
                        appStore.notifyError('Toggle failed', err instanceof Error ? err.message : String(err));
                      }
                    }}
                    class="px-2.5 py-1 text-xs font-medium rounded-md border"
                    style={g.is_announce
                      ? 'background-color: var(--warn-bg); border-color: var(--warn-border); color: var(--warn-text);'
                      : 'background-color: var(--bg-surface); border-color: var(--border-strong); color: var(--ink-primary);'}
                  >
                    Announce: {g.is_announce ? 'ON' : 'OFF'}
                  </button>

                  <button
                    type="button"
                    onclick={async () => {
                      try {
                        await api.leaveGroup(appStore.activeDeviceId!, g.jid);
                        appStore.notifyInfo('Left group', g.name);
                        selectedGroup = null;
                        await loadGroups();
                      } catch (err) {
                        appStore.notifyError('Leave failed', err instanceof Error ? err.message : String(err));
                      }
                    }}
                    class="px-2.5 py-1 text-xs font-medium btn-danger"
                  >
                    Leave Group
                  </button>
                </div>
              </div>

              <!-- Subject & Topic Editors -->
              <div class="grid grid-cols-1 md:grid-cols-2 gap-3 pt-3 border-t" style="border-color: var(--border-hairline);">
                <div class="flex gap-2">
                  <input
                    type="text"
                    bind:value={editName}
                    placeholder="Group subject"
                    class="flex-1 px-3 py-1.5 text-xs field-control"
                  />
                  <button
                    type="button"
                    onclick={async () => {
                      try {
                        await api.setGroupName(appStore.activeDeviceId!, g.jid, editName);
                        appStore.notifySuccess('Group name updated');
                        await loadGroups();
                      } catch (err) {
                        appStore.notifyError('Update failed', err instanceof Error ? err.message : String(err));
                      }
                    }}
                    class="px-3 py-1.5 text-xs font-medium btn-secondary"
                  >
                    Save Name
                  </button>
                </div>

                <div class="flex gap-2">
                  <input
                    type="text"
                    bind:value={editTopic}
                    placeholder="Group description / topic"
                    class="flex-1 px-3 py-1.5 text-xs field-control"
                  />
                  <button
                    type="button"
                    onclick={async () => {
                      try {
                        await api.setGroupTopic(appStore.activeDeviceId!, g.jid, editTopic);
                        appStore.notifySuccess('Topic updated');
                        await loadGroups();
                      } catch (err) {
                        appStore.notifyError('Update failed', err instanceof Error ? err.message : String(err));
                      }
                    }}
                    class="px-3 py-1.5 text-xs font-medium btn-secondary"
                  >
                    Save Topic
                  </button>
                </div>
              </div>

              <!-- Group Photo -->
              <div class="surface-inset p-3 flex flex-wrap items-center justify-between gap-2">
                <div class="flex flex-wrap items-center gap-2 min-w-0 flex-1">
                  <span class="text-xs font-medium text-[var(--ink-secondary)] shrink-0">Group Photo</span>
                  <input
                    bind:this={groupPhotoInputEl}
                    type="file"
                    accept="image/*"
                    onchange={(e) => {
                      groupPhotoFile = (e.currentTarget as HTMLInputElement).files?.[0] ?? null;
                    }}
                    class="text-xs text-[var(--ink-secondary)] file:mr-2 file:py-1 file:px-2.5 file:rounded-md file:border file:border-[var(--border-strong)] file:bg-[var(--bg-surface)] file:text-xs"
                  />
                </div>
                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    onclick={() => void handleSetGroupPhoto(false)}
                    disabled={groupPhotoSaving || !groupPhotoFile}
                    class="px-2.5 py-1 text-xs font-medium btn-secondary"
                  >
                    {groupPhotoSaving ? 'Saving...' : 'Upload Photo'}
                  </button>
                  <button
                    type="button"
                    onclick={() => void handleSetGroupPhoto(true)}
                    disabled={groupPhotoSaving}
                    class="px-2.5 py-1 text-xs font-medium btn-secondary"
                  >
                    Remove Photo
                  </button>
                </div>
              </div>

              <!-- Invite Link -->
              <div class="surface-inset p-3 flex flex-wrap items-center justify-between gap-2">
                <div class="min-w-0 flex-1">
                  <div class="text-xs font-medium text-[var(--ink-secondary)]">Invite Link</div>
                  <div class="text-xs mono-data text-[var(--ink-primary)] truncate">
                    {inviteLink || 'Click Get Link to fetch invite URL'}
                  </div>
                </div>
                <div class="flex items-center gap-1.5">
                  <button
                    type="button"
                    onclick={() => void fetchInviteLink(false)}
                    class="px-2.5 py-1 text-xs font-medium btn-secondary"
                  >
                    Get Link
                  </button>
                  {#if inviteLink}
                    <button
                      type="button"
                      onclick={async () => {
                        if (await copyToClipboard(inviteLink)) {
                          appStore.notifyInfo('Copied invite link');
                        }
                      }}
                      class="px-2.5 py-1 text-xs font-medium btn-secondary"
                    >
                      Copy
                    </button>
                  {/if}
                  <button
                    type="button"
                    onclick={() => void fetchInviteLink(true)}
                    class="px-2.5 py-1 text-xs font-medium btn-secondary"
                  >
                    Reset
                  </button>
                </div>
              </div>
            </div>

            <!-- Roster Leadership & Participants -->
            <div class="surface-card overflow-hidden">
              <div
                class="px-5 py-3.5 border-b flex flex-wrap items-center justify-between gap-2"
                style="border-color: var(--border-hairline);"
              >
                <h3 class="text-sm font-semibold text-[var(--ink-primary)]">
                  Participant Roster ({participants.length})
                </h3>
                <div class="flex flex-wrap items-center gap-2">
                  <input
                    type="text"
                    bind:value={addPhonesInput}
                    placeholder="Add phones (comma separated)"
                    class="px-2.5 py-1 text-xs mono-data field-control w-48"
                  />
                  <button
                    type="button"
                    onclick={() =>
                      void mutateMember(
                        'add',
                        addPhonesInput
                          .split(',')
                          .map((s) => s.trim())
                          .filter(Boolean),
                      )}
                    class="px-2.5 py-1 text-xs font-semibold btn-primary"
                  >
                    Add
                  </button>
                  <button
                    type="button"
                    onclick={() => void handleExportCsv()}
                    class="inline-flex items-center gap-1 px-2.5 py-1 text-xs font-medium btn-secondary"
                  >
                    <Icon name="download" class="w-3.5 h-3.5" />
                    CSV Export
                  </button>
                </div>
              </div>

              <div class="max-h-72 overflow-y-auto divide-y divide-[var(--border-hairline)]">
                {#if participants.length === 0}
                  <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">No participants listed</div>
                {:else}
                  {#each participants as p (p.jid)}
                    <div class="px-5 py-2.5 flex flex-wrap items-center justify-between gap-2 text-xs">
                      <div class="flex items-center gap-2 min-w-0">
                        <div class="min-w-0">
                          {#if p.display_name}
                            <div class="font-semibold text-[var(--ink-primary)] truncate">
                              {p.display_name}
                            </div>
                          {/if}
                          <div class="mono-data text-[var(--ink-secondary)] truncate">{p.jid}</div>
                        </div>
                        {#if p.is_super_admin}
                          <span
                            class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                            style="background-color: var(--pine-soft); border-color: var(--pine-border); color: var(--pine-700);"
                          >
                            Super-Admin
                          </span>
                        {:else if p.is_admin}
                          <span
                            class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                            style="background-color: var(--bg-inset); border-color: var(--border-hairline); color: var(--ink-primary);"
                          >
                            Admin
                          </span>
                        {/if}
                      </div>

                      <div class="flex items-center gap-1.5 shrink-0">
                        {#if !p.is_admin}
                          <button
                            type="button"
                            onclick={() => void mutateMember('promote', [p.jid])}
                            class="px-2 py-1 text-[11px] font-medium btn-secondary"
                          >
                            Promote
                          </button>
                        {:else if !p.is_super_admin}
                          <button
                            type="button"
                            onclick={() => void mutateMember('demote', [p.jid])}
                            class="px-2 py-1 text-[11px] font-medium btn-secondary"
                          >
                            Demote
                          </button>
                        {/if}
                        <button
                          type="button"
                          onclick={() => void mutateMember('remove', [p.jid])}
                          class="px-2 py-1 text-[11px] font-medium btn-danger"
                        >
                          Remove
                        </button>
                      </div>
                    </div>
                  {/each}
                {/if}
              </div>
            </div>

            <!-- Pending Join Requests -->
            {#if joinRequests.length > 0}
              <div class="surface-card overflow-hidden">
                <div
                  class="px-5 py-3 border-b flex items-center justify-between"
                  style="border-color: var(--border-hairline);"
                >
                  <h3 class="text-sm font-semibold text-[var(--ink-primary)]">
                    Pending Join Requests ({joinRequests.length})
                  </h3>
                </div>
                <div class="divide-y divide-[var(--border-hairline)]">
                  {#each joinRequests as req (req.jid)}
                    <div class="px-5 py-2.5 flex flex-wrap items-center justify-between gap-2 text-xs">
                      <div>
                        <div class="mono-data text-[var(--ink-primary)]">{req.jid}</div>
                        {#if req.requested_at}
                          <div class="text-[11px] text-[var(--ink-muted)]">
                            Requested {formatTime(req.requested_at)}
                          </div>
                        {/if}
                      </div>
                      <div class="flex gap-1.5">
                        <button
                          type="button"
                          onclick={() => void resolveRequest(req.jid, true)}
                          class="px-2.5 py-1 text-xs font-semibold btn-primary"
                        >
                          Approve
                        </button>
                        <button
                          type="button"
                          onclick={() => void resolveRequest(req.jid, false)}
                          class="px-2.5 py-1 text-xs font-medium btn-danger"
                        >
                          Reject
                        </button>
                      </div>
                    </div>
                  {/each}
                </div>
              </div>
            {/if}
          {/if}
        </div>
      </div>
    </div>
  {:else}
    <!-- Directory, Privacy & Newsletters -->
    <div class="grid grid-cols-1 lg:grid-cols-12 gap-5 items-start">
      <!-- Left: Phone Check + Contacts Detailed + Privacy/Blocklist -->
      <div class="lg:col-span-6 space-y-5">
        <!-- Phone Number WhatsApp Check -->
        <div class="surface-card p-5 space-y-3">
          <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
            Phone Number WhatsApp Check
          </h2>
          <form onsubmit={handlePhoneCheck} class="flex gap-2">
            <input
              type="text"
              bind:value={checkPhoneInput}
              placeholder="+14155550199, 447700900123"
              required
              class="flex-1 px-3 py-1.5 text-xs mono-data field-control"
            />
            <button
              type="submit"
              disabled={checkLoading}
              class="px-3.5 py-1.5 text-xs font-semibold btn-primary"
            >
              {checkLoading ? 'Checking...' : 'Verify'}
            </button>
          </form>

          {#if checkResults.length > 0}
            <div class="divide-y divide-[var(--border-hairline)] border rounded-md" style="border-color: var(--border-hairline);">
              {#each checkResults as res (res.query)}
                <div class="px-3 py-2 flex flex-wrap items-center justify-between gap-2 text-xs">
                  <div>
                    <div class="mono-data font-medium text-[var(--ink-primary)]">{res.query}</div>
                    {#if res.jid}
                      <div class="mono-data text-[11px] text-[var(--ink-secondary)]">{res.jid}</div>
                    {/if}
                  </div>
                  <div class="flex items-center gap-2">
                    <span
                      class="px-2 py-0.5 rounded-full text-[11px] font-semibold border"
                      style={res.is_on_whatsapp
                        ? 'background-color: var(--ok-bg); border-color: var(--ok-border); color: var(--ok-text);'
                        : 'background-color: var(--danger-bg); border-color: var(--danger-border); color: var(--danger-text);'}
                    >
                      {res.is_on_whatsapp ? 'Registered' : 'Not Registered'}
                    </span>
                    {#if res.is_on_whatsapp}
                      <button
                        type="button"
                        onclick={() => void handleInspectUser(res.jid || res.query)}
                        class="px-2 py-0.5 text-[11px] font-medium btn-secondary"
                      >
                        User Info
                      </button>
                    {/if}
                  </div>
                </div>
              {/each}
            </div>
          {/if}

          {#if inspectedUser}
            <div class="surface-inset p-3.5 text-xs space-y-2">
              <div class="flex items-start justify-between gap-3">
                <div class="flex items-center gap-2.5 min-w-0">
                  {#if inspectedAvatar?.url}
                    <img
                      src={inspectedAvatar.url}
                      alt={inspectedUser.jid}
                      class="w-10 h-10 rounded-full object-cover border shrink-0"
                      style="border-color: var(--border-hairline);"
                    />
                  {/if}
                  <div class="min-w-0">
                    <div class="font-semibold text-[var(--ink-primary)] truncate">
                      Profile: <span class="mono-data">{inspectedUser.jid}</span>
                    </div>
                    <div class="text-[var(--ink-secondary)]">
                      Verified Name: <span class="text-[var(--ink-primary)]">{inspectedUser.verified_name || '—'}</span>
                    </div>
                  </div>
                </div>
                <button
                  type="button"
                  onclick={() => void handleSubscribePresence(inspectedUser!.jid)}
                  disabled={subscribingPresence}
                  class="px-2.5 py-1 text-[11px] font-medium btn-secondary shrink-0"
                >
                  {subscribingPresence ? 'Subscribing...' : 'Subscribe Presence'}
                </button>
              </div>
              <div class="text-[var(--ink-secondary)]">
                Status: <span class="text-[var(--ink-primary)]">{inspectedUser.status || '—'}</span>
              </div>
              <div class="text-[var(--ink-secondary)]">
                Linked Devices: <span class="mono-data text-[var(--ink-primary)]">{inspectedUser.devices.length}</span>
              </div>
              {#if inspectedBiz && (inspectedBiz.category || inspectedBiz.description || inspectedBiz.email || inspectedBiz.website || inspectedBiz.address)}
                <div class="pt-2 border-t space-y-1" style="border-color: var(--border-hairline);">
                  <div class="font-semibold text-[var(--ink-primary)]">Business Profile</div>
                  {#if inspectedBiz.category}
                    <div class="text-[var(--ink-secondary)]">Category: <span class="text-[var(--ink-primary)]">{inspectedBiz.category}</span></div>
                  {/if}
                  {#if inspectedBiz.description}
                    <div class="text-[var(--ink-secondary)]">Description: <span class="text-[var(--ink-primary)]">{inspectedBiz.description}</span></div>
                  {/if}
                  {#if inspectedBiz.address}
                    <div class="text-[var(--ink-secondary)]">Address: <span class="text-[var(--ink-primary)]">{inspectedBiz.address}</span></div>
                  {/if}
                  {#if inspectedBiz.email}
                    <div class="text-[var(--ink-secondary)]">Email: <span class="mono-data text-[var(--ink-primary)]">{inspectedBiz.email}</span></div>
                  {/if}
                  {#if inspectedBiz.website}
                    <div class="text-[var(--ink-secondary)]">Website: <span class="mono-data text-[var(--ink-primary)]">{inspectedBiz.website}</span></div>
                  {/if}
                </div>
              {/if}
            </div>
          {/if}
        </div>

        <!-- Detailed Contacts Directory -->
        <div class="surface-card overflow-hidden">
          <div
            class="px-5 py-3.5 border-b flex flex-wrap items-center justify-between gap-2"
            style="border-color: var(--border-hairline);"
          >
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              Detailed Contacts ({contacts.length})
            </h2>
            <div class="flex items-center gap-2">
              <input
                type="text"
                bind:value={contactsSearch}
                onkeydown={(e) => e.key === 'Enter' && void loadContactsDetailed()}
                placeholder="Filter contacts..."
                class="px-2.5 py-1 text-xs field-control w-40"
              />
              <button
                type="button"
                onclick={() => void loadContactsDetailed()}
                class="px-2.5 py-1 text-xs font-medium btn-secondary"
              >
                Search
              </button>
            </div>
          </div>

          <div class="max-h-72 overflow-y-auto divide-y divide-[var(--border-hairline)]">
            {#if contactsLoading && contacts.length === 0}
              <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">Loading contacts...</div>
            {:else if contacts.length === 0}
              <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">No contacts match filter.</div>
            {:else}
              {#each contacts as c (c.jid)}
                <div class="px-5 py-2.5 flex items-center justify-between gap-3 text-xs">
                  <div class="min-w-0">
                    <div class="font-semibold text-[var(--ink-primary)] truncate">
                      {c.name || c.push_name || c.phone || c.jid}
                    </div>
                    <div class="mono-data text-[11px] text-[var(--ink-secondary)] truncate">{c.jid}</div>
                  </div>
                  {#if c.phone}
                    <span class="mono-data text-[11px] text-[var(--ink-muted)] shrink-0">{c.phone}</span>
                  {/if}
                </div>
              {/each}
            {/if}
          </div>
        </div>

        <!-- Account Privacy & Blocklist -->
        <div class="surface-card p-5 space-y-4">
          <div class="flex items-center justify-between">
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              Account Privacy &amp; Blocklist
            </h2>
            {#if privacyLoading}
              <span class="text-xs text-[var(--ink-muted)]">Syncing...</span>
            {/if}
          </div>

          {#if privacy}
            <dl class="grid grid-cols-2 sm:grid-cols-3 gap-2.5 text-xs">
              <div class="surface-inset p-2.5">
                <dt class="text-[var(--ink-secondary)]">Last Seen</dt>
                <dd class="font-semibold text-[var(--ink-primary)] mt-0.5 capitalize">{privacy.last_seen}</dd>
              </div>
              <div class="surface-inset p-2.5">
                <dt class="text-[var(--ink-secondary)]">Profile Photo</dt>
                <dd class="font-semibold text-[var(--ink-primary)] mt-0.5 capitalize">{privacy.profile}</dd>
              </div>
              <div class="surface-inset p-2.5">
                <dt class="text-[var(--ink-secondary)]">Status</dt>
                <dd class="font-semibold text-[var(--ink-primary)] mt-0.5 capitalize">{privacy.status}</dd>
              </div>
              <div class="surface-inset p-2.5">
                <dt class="text-[var(--ink-secondary)]">Group Add</dt>
                <dd class="font-semibold text-[var(--ink-primary)] mt-0.5 capitalize">{privacy.group_add}</dd>
              </div>
              <div class="surface-inset p-2.5">
                <dt class="text-[var(--ink-secondary)]">Read Receipts</dt>
                <dd class="font-semibold text-[var(--ink-primary)] mt-0.5 capitalize">{privacy.read_receipts}</dd>
              </div>
            </dl>
          {/if}

          <div class="pt-3 border-t space-y-2.5" style="border-color: var(--border-hairline);">
            <div class="flex gap-2">
              <input
                type="text"
                bind:value={blockPhoneInput}
                placeholder="Phone or JID to block"
                class="flex-1 px-3 py-1.5 text-xs mono-data field-control"
              />
              <button
                type="button"
                onclick={() => void handleBlockToggle(blockPhoneInput, true)}
                class="px-3 py-1.5 text-xs font-medium btn-danger"
              >
                Block
              </button>
            </div>

            {#if blocklist.length > 0}
              <div class="divide-y divide-[var(--border-hairline)] border rounded-md" style="border-color: var(--border-hairline);">
                {#each blocklist as bjid (bjid)}
                  <div class="px-3 py-2 flex items-center justify-between text-xs">
                    <span class="mono-data text-[var(--ink-primary)]">{bjid}</span>
                    <button
                      type="button"
                      onclick={() => void handleBlockToggle(bjid, false)}
                      class="px-2 py-0.5 text-[11px] font-medium btn-secondary"
                    >
                      Unblock
                    </button>
                  </div>
                {/each}
              </div>
            {:else}
              <p class="text-xs text-[var(--ink-muted)]">No blocked JIDs.</p>
            {/if}
          </div>
        </div>
      </div>

      <!-- Right: Newsletters / Channels -->
      <div class="lg:col-span-6 space-y-5">
        <div class="surface-card p-5 space-y-4">
          <div class="flex items-center justify-between gap-2">
            <h2 class="text-[15px] font-semibold text-[var(--ink-primary)]">
              Followed Newsletters ({newsletters.length})
            </h2>
          </div>

          <form onsubmit={handleLookupNewsletter} class="flex flex-wrap gap-2">
            <select bind:value={nlLookupMode} class="px-2.5 py-1.5 text-xs field-control">
              <option value="newsletter_id">Channel ID</option>
              <option value="invite">Invite Code</option>
            </select>
            <input
              type="text"
              bind:value={nlLookupInput}
              placeholder={nlLookupMode === 'newsletter_id' ? '120363...@newsletter' : 'Invite code or URL'}
              required
              class="flex-1 min-w-[160px] px-3 py-1.5 text-xs mono-data field-control"
            />
            <button type="submit" class="px-3 py-1.5 text-xs font-semibold btn-primary">
              Inspect
            </button>
          </form>

          <div class="divide-y divide-[var(--border-hairline)] border rounded-md" style="border-color: var(--border-hairline);">
            {#if newslettersLoading && newsletters.length === 0}
              <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">Loading channels...</div>
            {:else if newsletters.length === 0}
              <div class="p-6 text-center text-xs text-[var(--ink-secondary)]">
                No followed newsletters for this device slot.
              </div>
            {:else}
              {#each newsletters as nl (nl.jid)}
                {@const active = selectedNewsletter?.jid === nl.jid}
                <div
                  class="px-3.5 py-2.5 flex flex-wrap items-center justify-between gap-2 text-xs"
                  style={active ? 'background-color: var(--pine-soft);' : ''}
                >
                  <button
                    type="button"
                    onclick={() => void selectNewsletter(nl)}
                    class="text-left min-w-0 flex-1"
                  >
                    <div class="font-semibold text-[var(--ink-primary)] truncate">{nl.name}</div>
                    <div class="text-[11px] text-[var(--ink-secondary)] tabular-nums">
                      {nl.subscriber_count.toLocaleString()} subscribers
                      {#if nl.role} &middot; {nl.role}{/if}
                    </div>
                  </button>
                  <button
                    type="button"
                    onclick={() => void handleFollowNewsletter(nl.jid, false)}
                    class="px-2.5 py-1 text-[11px] font-medium btn-secondary"
                  >
                    Unfollow
                  </button>
                </div>
              {/each}
            {/if}
          </div>
        </div>

        {#if selectedNewsletter}
          <div class="surface-card p-5 space-y-3">
            <div class="flex flex-wrap items-start justify-between gap-2">
              <div>
                <h3 class="text-sm font-semibold text-[var(--ink-primary)]">{selectedNewsletter.name}</h3>
                <div class="text-xs mono-data text-[var(--ink-secondary)]">{selectedNewsletter.jid}</div>
                {#if selectedNewsletter.description}
                  <p class="text-xs text-[var(--ink-secondary)] mt-1">{selectedNewsletter.description}</p>
                {/if}
              </div>
              <div class="flex items-center gap-1.5">
                <button
                  type="button"
                  onclick={() => void handleFollowNewsletter(selectedNewsletter!.jid, true)}
                  class="px-2.5 py-1 text-xs font-semibold btn-primary"
                >
                  Follow
                </button>
                <button
                  type="button"
                  onclick={() => void handleFollowNewsletter(selectedNewsletter!.jid, false)}
                  class="px-2.5 py-1 text-xs font-medium btn-secondary"
                >
                  Unfollow
                </button>
              </div>
            </div>

            <div class="border-t pt-3 space-y-2" style="border-color: var(--border-hairline);">
              <div class="text-xs font-semibold text-[var(--ink-primary)]">Recent Channel Messages</div>
              {#if nlMessagesLoading}
                <div class="text-xs text-[var(--ink-secondary)] py-4">Loading channel feed...</div>
              {:else if nlMessages.length === 0}
                <div class="surface-inset p-4 text-center text-xs text-[var(--ink-secondary)]">
                  No messages returned for this channel.
                </div>
              {:else}
                <div class="space-y-2 max-h-80 overflow-y-auto">
                  {#each nlMessages as m (m.server_id)}
                    <div class="surface-inset p-3 text-xs space-y-1">
                      <div class="flex items-center justify-between text-[11px] text-[var(--ink-secondary)] mono-data">
                        <span>#{m.server_id} &middot; {m.message_type}</span>
                        <span>{formatTime(m.timestamp)}</span>
                      </div>
                      <div class="text-[var(--ink-primary)] whitespace-pre-wrap break-words">
                        {m.text || '(media / non-text update)'}
                      </div>
                      <div class="text-[11px] text-[var(--ink-muted)] tabular-nums">
                        {m.views} views &middot; {m.reactions_count} reactions
                      </div>
                    </div>
                  {/each}
                </div>
              {/if}
            </div>
          </div>
        {/if}
      </div>
    </div>
  {/if}
</div>

{#if showCreateModal}
  <div class="fixed inset-0 z-50 flex items-center justify-center p-4">
    <button
      type="button"
      onclick={() => (showCreateModal = false)}
      class="fixed inset-0 bg-[#161A18]/45 cursor-default"
      aria-label="Close modal backdrop"
    ></button>
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Create WhatsApp Group"
      class="relative z-10 surface-card popover-shadow max-w-md w-full p-5"
    >
      <form onsubmit={handleCreateGroup} class="space-y-4">
        <div class="flex items-center justify-between">
          <h3 class="text-[15px] font-semibold text-[var(--ink-primary)]">Create WhatsApp Group</h3>
          <button
            type="button"
            onclick={() => (showCreateModal = false)}
            class="text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
            aria-label="Close modal"
          >
            <Icon name="x" class="w-4 h-4" />
          </button>
        </div>
        <div>
          <label for="grp-title" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">Group Title</label>
          <input id="grp-title" type="text" bind:value={newTitle} required class="w-full px-3 py-2 text-xs field-control" />
        </div>
        <div>
          <label for="grp-members" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
            Initial Participants (comma or newline separated)
          </label>
          <textarea id="grp-members" rows="3" bind:value={newParticipants} placeholder="14155550142, 447700900123" class="w-full px-3 py-2 text-xs mono-data field-control"></textarea>
        </div>
        <div class="flex justify-end gap-2">
          <button type="button" onclick={() => (showCreateModal = false)} class="px-3 py-1.5 text-xs font-medium btn-secondary">
            Cancel
          </button>
          <button type="submit" class="px-4 py-1.5 text-xs font-semibold btn-primary">
            Create Group
          </button>
        </div>
      </form>
    </div>
  </div>
{/if}

{#if showJoinModal}
  <div class="fixed inset-0 z-50 flex items-center justify-center p-4">
    <button
      type="button"
      onclick={() => (showJoinModal = false)}
      class="fixed inset-0 bg-[#161A18]/45 cursor-default"
      aria-label="Close modal backdrop"
    ></button>
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Join Group via Invite Link"
      class="relative z-10 surface-card popover-shadow max-w-md w-full p-5"
    >
      <form onsubmit={handleJoinLink} class="space-y-4">
        <div class="flex items-center justify-between">
          <h3 class="text-[15px] font-semibold text-[var(--ink-primary)]">Join Group via Invite Link</h3>
          <button
            type="button"
            onclick={() => (showJoinModal = false)}
            class="text-[var(--ink-muted)] hover:text-[var(--ink-primary)]"
            aria-label="Close modal"
          >
            <Icon name="x" class="w-4 h-4" />
          </button>
        </div>
        <div>
          <label for="join-link" class="block text-xs font-medium text-[var(--ink-primary)] mb-1">
            Invite Link or Code
          </label>
          <div class="flex gap-2">
            <input
              id="join-link"
              type="text"
              bind:value={joinLinkInput}
              required
              placeholder="https://chat.whatsapp.com/..."
              class="flex-1 px-3 py-1.5 text-xs mono-data field-control"
            />
            <button type="button" onclick={() => void handleInspectLink()} class="px-3 py-1.5 text-xs font-medium btn-secondary">
              Inspect
            </button>
          </div>
        </div>
        {#if linkPreview}
          <div class="surface-inset p-3 text-xs space-y-1">
            <div class="font-semibold text-[var(--ink-primary)]">{linkPreview.name}</div>
            <div class="mono-data text-[11px] text-[var(--ink-secondary)]">{linkPreview.jid}</div>
            {#if linkPreview.topic}
              <div class="text-[var(--ink-secondary)]">{linkPreview.topic}</div>
            {/if}
          </div>
        {/if}
        <div class="flex justify-end gap-2">
          <button type="button" onclick={() => (showJoinModal = false)} class="px-3 py-1.5 text-xs font-medium btn-secondary">
            Cancel
          </button>
          <button type="submit" class="px-4 py-1.5 text-xs font-semibold btn-primary">
            Join Group
          </button>
        </div>
      </form>
    </div>
  </div>
{/if}
