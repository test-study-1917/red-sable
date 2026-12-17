<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowLeftIcon from 'phosphor-svelte/lib/ArrowLeftIcon';
  import IconButton from '#lib/ui/primitives/IconButton.svelte';
  import { preferences } from '#lib/settings/preferences.svelte.js';
  import { afterNavigate, goto } from '$app/navigation';
  import { page } from '$app/state';
  import { Tabs } from 'bits-ui';
  import BookmarkList from './BookmarkList.svelte';
  import { i18n } from '#lib/i18n.js';
  import { useCoreClient } from '#lib/core/context.js';
  import AppPageShell from '#lib/ui/primitives/AppPageShell.svelte';
  import { dismissedInvites } from '#lib/rooms/dismissed-invites.svelte.js';
  import { isDeclining } from '#lib/rooms/invites.svelte.js';
  import { useRoomList } from '#lib/rooms/room-list.svelte.js';
  import UnreadBadge from '#lib/ui/primitives/UnreadBadge.svelte';
  import {
    countInvites,
    parseFilter,
    parseInboxTab,
    pendingInvites,
    type NotificationFilter,
  } from './inbox';
  import InviteList from './InviteList.svelte';
  import JoinRequestList from './JoinRequestList.svelte';
  import NotificationList from './NotificationList.svelte';

  const core = useCoreClient();
  const roomList = useRoomList();
  let inviteCounts = $derived({
    unread: 0,
    highlight: countInvites(
      roomList.rooms.filter(
        (room) => !isDeclining(room.room_id) && !dismissedInvites.has(room.room_id)
      )
    ),
    marked: false,
  });

  let tab = $derived(parseInboxTab(page.url.searchParams.get('tab')));
  let filter = $derived(parseFilter(page.url.searchParams.get('filter')));

  let enteredFromApp = false;
  afterNavigate(({ from, to, type }) => {
    if (from?.url.pathname === to?.url.pathname) return;
    enteredFromApp = Boolean(from?.route.id) && type !== 'popstate';
  });

  function back(): void {
    if (enteredFromApp || page.state.tabBack) {
      history.back();
      return;
    }
    void goto(resolve(preferences.showHome ? '/(app)/home' : '/(app)/direct'), { replace: true });
  }

  function selectTab(value: string): void {
    const url = new URL(page.url.href);
    url.searchParams.delete('tab');
    if (value !== 'notifications') url.searchParams.set('tab', value);
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- rewrites the query of the current, already resolved URL
    void goto(`${url.pathname}${url.search}`, { replace: true, reset: false });
  }

  function selectFilter(value: NotificationFilter): void {
    const url = new URL(page.url.href);
    url.searchParams.delete('filter');
    if (value !== 'all') url.searchParams.set('filter', value);
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- rewrites the query of the current, already resolved URL
    void goto(`${url.pathname}${url.search}`, { replace: true, reset: false });
  }
</script>

<AppPageShell title={i18n.t('nav.inbox')} density="compact">
  {#snippet leading()}
    <IconButton label={i18n.t('common.back')} variant="ghost" onclick={back}>
      <ArrowLeftIcon class="mirror-rtl" />
    </IconButton>
  {/snippet}
  <Tabs.Root bind:value={tab} onValueChange={selectTab} class="inbox">
    <Tabs.List class="inbox-tabs" aria-label={i18n.t('nav.inbox')}>
      <Tabs.Trigger value="notifications" class="inbox-tab">
        {i18n.t('inbox.notifications')}
      </Tabs.Trigger>
      <Tabs.Trigger value="bookmarks" class="inbox-tab">{i18n.t('inbox.bookmarks')}</Tabs.Trigger>
      <Tabs.Trigger value="invites" class="inbox-tab">
        {i18n.t('inbox.invitesTab', { defaultValue: 'Invites' })}
        <UnreadBadge counts={inviteCounts} aria-hidden="true" />
      </Tabs.Trigger>
      <Tabs.Trigger value="requests" class="inbox-tab">
        {i18n.t('room.membersRequests')}
      </Tabs.Trigger>
    </Tabs.List>
    <Tabs.Content value="notifications">
      {#key core.session?.account_id}
        <NotificationList {filter} onFilter={selectFilter} />
      {/key}
    </Tabs.Content>
    <Tabs.Content value="bookmarks"><BookmarkList /></Tabs.Content>
    <Tabs.Content value="invites">
      <InviteList />
      {#if pendingInvites(roomList.rooms).length === 0}
        <p class="empty">
          {i18n.t('inbox.invitesEmpty', { defaultValue: 'No pending invitations.' })}
        </p>
      {/if}
    </Tabs.Content>
    <Tabs.Content value="requests">
      <JoinRequestList />
    </Tabs.Content>
  </Tabs.Root>
</AppPageShell>

<style>
  :global(.inbox) {
    display: grid;
    gap: var(--space-300);
  }

  :global(.inbox-tabs) {
    border-bottom: var(--border-width) solid var(--surface-container-line);
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-300);
  }

  :global(.inbox-tab) {
    align-items: center;
    background: transparent;
    border: 0;
    border-bottom: var(--border-width-500) solid transparent;
    color: var(--surface-var-on-container);
    cursor: pointer;
    display: inline-flex;
    font: inherit;
    gap: var(--space-200);
    min-height: var(--control-height-400);
    padding: var(--space-200) var(--space-100);
  }

  :global(.inbox-tab[data-state='active']) {
    border-bottom-color: var(--primary-main);
    color: var(--primary-main);
    font-weight: var(--font-weight-medium);
  }

  :global(.inbox-tab:hover) {
    background: var(--surface-container-hover);
  }

  .empty {
    color: var(--surface-var-on-container);
    margin: 0;
    text-align: center;
  }

  @media (pointer: coarse) {
    :global(.inbox-tab) {
      min-height: 2.75rem;
    }
  }
</style>
