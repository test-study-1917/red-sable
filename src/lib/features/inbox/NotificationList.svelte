<script lang="ts">
  import { redactName } from '#lib/privacy/redact.js';
  import type {
    InboxItemView,
    PerMessageProfileView,
    TimelineItemView,
  } from '#src/generated/protocol';
  import { goto } from '$app/navigation';
  import { onDestroy, tick } from 'svelte';
  import ChecksIcon from 'phosphor-svelte/lib/ChecksIcon';
  import { useCoreClient } from '#lib/core/context.js';
  import { toasts } from '#lib/ui/toasts.svelte.js';
  import { preferences } from '#lib/settings/preferences.svelte.js';
  import { i18n } from '#lib/i18n.js';
  import {
    backfillSignal,
    focusRowAt,
    groupNotifications,
    senderName,
    type NotificationFilter,
  } from './inbox';
  import { InboxFeed, useUnreadInboxBackfill } from './inbox-feed.svelte';
  import InboxFeedRow from './InboxFeedRow.svelte';
  import NotificationReason from './NotificationReason.svelte';
  import MessagePreview from '#lib/features/room/messages/MessagePreview.svelte';
  import PreviewSegments from '#lib/features/room/messages/PreviewSegments.svelte';
  import { previewSegments } from '#lib/features/room/messages/reply-preview.js';
  import { undecrypted, useEventItems } from '#lib/features/room/messages/event-items.svelte.js';
  import { markQuote, quoteDocument } from '#lib/features/room/messages/selected-quote.js';
  import { mediaPreviewSettings } from '#lib/settings/media-previews.svelte.js';
  import MentionProfile from '#lib/features/room/members/MentionProfile.svelte';
  import { MemberProfile } from '#lib/features/room/members/member-profile.svelte.js';
  import { parseMatrixLink, type MatrixLink } from '#lib/rooms/matrix-link.js';
  import { roomSectionPath } from '#lib/rooms/permalink.js';
  import { splitVia } from '#lib/rooms/join-address.js';
  import { afterOverlayPops } from '#lib/platform/overlay-back.svelte.js';
  import { useRoomList } from '#lib/rooms/room-list.svelte.js';
  import Button from '#lib/ui/primitives/Button.svelte';
  import IconButton from '#lib/ui/primitives/IconButton.svelte';
  import { DisplayNames } from './display-names.svelte.js';

  interface Props {
    filter: NotificationFilter;
    onFilter: (filter: NotificationFilter) => void;
  }

  let { filter, onFilter }: Props = $props();
  const core = useCoreClient();
  const roomList = useRoomList();
  const events = useEventItems();
  const names = new DisplayNames(core);
  const memberProfile = new MemberProfile(core);
  const feed = new InboxFeed(core.rpc.notifications, null, true);
  const unreadBackfill = useUnreadInboxBackfill();
  const headingId = $props.id();
  const filters = [
    { value: 'all', label: 'inbox.filterAll', empty: 'inbox.notificationsEmptyAll' },
    { value: 'replies', label: 'inbox.filterReplies', empty: 'inbox.notificationsEmptyReplies' },
    { value: 'mentions', label: 'inbox.filterMentions', empty: 'inbox.notificationsEmptyMentions' },
    { value: 'threads', label: 'inbox.filterThreads', empty: 'inbox.notificationsEmptyThreads' },
    { value: 'direct', label: 'inbox.filterDirect', empty: 'inbox.notificationsEmptyDirect' },
  ] as const;
  const PAGE_SIZE = 30;
  let section = $state<HTMLElement>();
  let heading = $state<HTMLElement>();
  let profileRoomId = $state('');
  let includeRead = $state(false);
  let requestedReadHistory = false;
  let byRoom = $state(false);
  let pageSize = $state(PAGE_SIZE);
  let marking = $state(false);
  let waiting = $derived(backfillSignal(roomList.rooms));
  let counts = $derived(feed.counts);
  let backfilling = $derived(feed.backfilling || unreadBackfill()?.backfilling === true);
  let failed = $derived(feed.failed || unreadBackfill()?.backfillFailed === true);
  let ownId = $derived(core.session?.user_id ?? '');
  let ownName = $derived(ownId ? names.rawName(ownId) : '');
  let rows = $derived(feed.items.filter((item) => includeRead || !item.read));
  let groups = $derived(
    byRoom
      ? groupNotifications(rows, rows.length).map((group) => ({
          key: group.roomId,
          items: group.items,
        }))
      : rows.map((item) => ({ key: item.event_id, items: [item] }))
  );

  function load(): Promise<void> {
    return feed.load(filter, includeRead, pageSize);
  }

  $effect(() => {
    void waiting;
    void load();
  });
  $effect(() =>
    core.subscribeEvents((event) => {
      if (event.type === 'inbox_changed') void load();
    })
  );

  onDestroy(() => {
    feed.dispose();
    memberProfile.close();
  });

  function toggleRead(): void {
    includeRead = !includeRead;
    pageSize = PAGE_SIZE;
    if (includeRead && !requestedReadHistory) {
      requestedReadHistory = true;
      void feed.backfill(true).then(load);
    }
  }

  async function retry(): Promise<void> {
    const unread = unreadBackfill();
    if (unread?.backfillFailed) await unread.backfill(false);
    if (feed.backfillFailed) await feed.backfill(true);
    if (feed.loadFailed) await load();
  }

  async function loadOlder(): Promise<void> {
    if (!feed.hasMore) await feed.backfill(true);
    pageSize += PAGE_SIZE;
  }

  async function markSeen(eventIds: string[] | null): Promise<void> {
    if (eventIds) await core.rpc.notifications.markNotificationsSeen({ event_ids: eventIds });
    if (!eventIds) await core.rpc.notifications.markAllNotificationsSeen({});
    await load();
  }

  async function markRead(
    group: InboxItemView[] | null,
    element?: HTMLButtonElement
  ): Promise<void> {
    marking = true;
    const index = group ? groups.findIndex((row) => row.items === group) : 0;
    const hadFocus = element === document.activeElement;
    try {
      await markSeen(
        group ? group.filter((item) => !item.read).map((item) => item.event_id) : null
      );
      if (hadFocus) {
        await tick();
        focusRowAt(section, heading, index);
      }
    } catch (error) {
      console.warn('[sable inbox] marking notifications read failed', error);
      toasts.error(i18n.t('errors.actionFailed'));
    } finally {
      marking = false;
    }
  }

  async function openMessage(
    item: InboxItemView,
    eventId: string,
    event?: MouseEvent
  ): Promise<void> {
    if (
      event &&
      (event.button !== 0 || event.ctrlKey || event.metaKey || event.altKey || event.shiftKey)
    )
      return;
    event?.preventDefault();
    if (!item.read) {
      try {
        await markSeen([item.event_id]);
      } catch (error) {
        console.warn('[sable inbox] marking the notification read failed', error);
      }
    }
    await afterOverlayPops();
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- roomSectionPath resolves the route itself
    void goto(roomSectionPath(roomList.rooms, item.room_id, eventId));
  }

  function openProfile(
    roomId: string,
    userId: string,
    anchor: HTMLElement,
    pmp?: PerMessageProfileView | null
  ): void {
    profileRoomId = roomId;
    if (pmp) {
      memberProfile.showPmp(userId, anchor, pmp);
      return;
    }
    void memberProfile.show(userId, anchor);
  }

  function handleMatrixLink(roomId: string, link: MatrixLink, anchor: HTMLAnchorElement): void {
    if (link.kind === 'user') {
      openProfile(roomId, link.user_id, anchor);
      return;
    }
    const path = roomSectionPath(
      roomList.rooms,
      link.room_id,
      link.kind === 'event' ? link.event_id : null,
      splitVia(anchor.href).via
    );
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- roomSectionPath resolves the route itself
    void afterOverlayPops().then(() => goto(path));
  }

  function highlightMention(
    item: InboxItemView,
    userId: string,
    displayName: string,
    message: TimelineItemView | null
  ) {
    if (item.kind !== 'mention' && item.kind !== 'keyword') return;
    return (node: HTMLElement) => {
      let remove: (() => void) | null = null;
      function center(mark: Element): void {
        const bounds = mark.getBoundingClientRect();
        node.scrollTop +=
          bounds.top - node.getBoundingClientRect().top - (node.clientHeight - bounds.height) / 2;
      }
      const frame = requestAnimationFrame(() => {
        const body = node.querySelector<HTMLElement>(
          message ? '.formatted-body' : '.fallback-body'
        );
        if (!body) return;
        if (item.kind === 'mention') {
          const ownLink = [...body.querySelectorAll<HTMLAnchorElement>('a[href]')].find(
            (anchor) => {
              const link = parseMatrixLink(anchor.href);
              return link?.kind === 'user' && link.user_id === userId;
            }
          );
          const mention = ownLink ?? body.querySelector('[data-mx-room-mention]');
          if (mention) {
            mention.classList.add('inbox-mention-highlight');
            remove = () => mention.classList.remove('inbox-mention-highlight');
            center(mention);
            return;
          }
        }
        const { body: source } = quoteDocument(body);
        const names = [userId, '@room', displayName, item.keyword];
        const terms = (item.kind === 'keyword' ? [item.keyword] : names)
          .filter((term): term is string => !!term)
          .sort((left, right) => right.length - left.length);
        if (terms.length === 0) return;
        const pattern = terms.map((term) => term.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('|');
        const found = new RegExp(pattern, 'iu').exec(source);
        if (!found) return;
        remove = markQuote(body, {
          body: source,
          text: found[0],
          start: found.index,
          end: found.index + found[0].length,
          attachment: null,
        });
        const mark = body.querySelector('mark.quoted-passage-highlight');
        if (mark) center(mark);
      });
      return () => {
        cancelAnimationFrame(frame);
        remove?.();
      };
    };
  }

  function previewScroll(node: HTMLElement): () => void {
    const resize = new ResizeObserver(() => {
      const overflows = node.scrollHeight > node.clientHeight;
      node.classList.toggle('has-overflow', overflows);
      node.tabIndex = overflows ? 0 : -1;
    });
    resize.observe(node);
    resize.observe(node.children[0]);
    return () => resize.disconnect();
  }
</script>

<section aria-labelledby={headingId} aria-busy={backfilling} bind:this={section}>
  <h2 class="screen-reader-only" id={headingId} tabindex="-1" bind:this={heading}>
    {i18n.t('inbox.notifications')}
  </h2>
  <div class="controls">
    <div class="filters">
      <div class="categories" role="group" aria-label={i18n.t('inbox.filterLabel')}>
        {#each filters as { value, label } (value)}
          <Button
            variant="ghost"
            class="choice"
            aria-pressed={value === filter}
            onclick={() => {
              onFilter(value);
            }}
          >
            {i18n.t(label)}
            {#if value === 'direct'}
              {#if counts.direct}<span class="unread-dot"
                  ><span class="screen-reader-only">{i18n.t('inbox.unread')}</span></span
                >{/if}
            {:else if counts[value] > 0}
              <span class="count">{counts[value]}</span>
            {/if}
          </Button>
        {/each}
      </div>
      <Button
        variant={byRoom ? 'primary' : 'ghost'}
        aria-pressed={byRoom}
        onclick={() => {
          byRoom = !byRoom;
        }}>{i18n.t('inbox.groupByRoom')}</Button
      >
      <Button
        variant={includeRead ? 'primary' : 'ghost'}
        aria-pressed={includeRead}
        onclick={toggleRead}
      >
        {i18n.t('inbox.showRead')}
      </Button>
    </div>
    <Button
      variant="ghost"
      class="mark-all"
      disabled={marking ||
        !(
          counts.total ||
          counts.direct ||
          counts.room_messages ||
          (preferences.inboxRoomEvents && counts.room_events)
        )}
      onclick={() => void markRead(null)}
    >
      {i18n.t('inbox.markAllRead')}
    </Button>
  </div>

  {#if failed}
    <div class="notice" role="alert">
      <p>{i18n.t('inbox.loadFailed')}</p>
      <Button variant="secondary" size="small" disabled={backfilling} onclick={() => void retry()}
        >{i18n.t('common.tryAgain')}</Button
      >
    </div>
  {/if}
  {#if groups.length === 0}
    {#if !failed}
      <p class="empty" role="status">
        {i18n.t(
          !feed.loaded || backfilling
            ? 'inbox.checking'
            : includeRead
              ? 'inbox.notificationsEmptyHistory'
              : (filters.find((option) => option.value === filter)?.empty ??
                'inbox.notificationsEmptyAll')
        )}
      </p>
    {/if}
  {:else}
    <ul class="feed">
      {#each groups as group (group.key)}
        {@const first = group.items[0]}
        {@const roomId = first.room_id}
        {@const name = redactName(roomList.labelFor(roomId), roomId)}
        {@const read = group.items.every((item) => item.read)}
        <InboxFeedRow
          compact
          {roomId}
          eventId={first.event_id}
          {name}
          class={{ read }}
          onOpen={(event) => void openMessage(first, first.event_id, event)}
        >
          <span class="room-name">{name}</span>
          {#snippet message()}
            {#each group.items as item (item.event_id)}
              {@const event = events.get(roomId, item.event_id) ?? null}
              {@const message = undecrypted(event) ? null : event}
              <div class="notification">
                <NotificationReason {item} {message} focused />
                <div
                  class="scrollable-preview"
                  role="region"
                  aria-label={i18n.t('inbox.messagePreview')}
                  {@attach previewScroll}
                  {@attach highlightMention(item, ownId, ownName, message)}
                >
                  <MessagePreview
                    timeline
                    {roomId}
                    eventId={item.event_id}
                    item={message}
                    loadPreviewProfile
                    onSenderProfile={(userId, anchor, pmp) =>
                      openProfile(roomId, userId, anchor, pmp)}
                    onMatrixLink={(link, anchor) => handleMatrixLink(roomId, link, anchor)}
                    onJumpToEvent={(eventId) => void openMessage(item, eventId)}
                    onOpenMedia={(eventId) => void openMessage(item, eventId)}
                    timeAction={{
                      label: i18n.t('inbox.openMessage'),
                      run: () => void openMessage(item, item.event_id),
                    }}
                  >
                    {#snippet fallback()}
                      <p class="preview">
                        <!-- eslint-disable-next-line no-restricted-properties -- no timeline profile is available -->
                        <strong>{redactName(item.sender_name, senderName(item.sender))}</strong>
                        {#if item.body !== null}
                          {#key item.body}
                            <span class="fallback-body"
                              ><PreviewSegments
                                segments={previewSegments(
                                  item.body,
                                  mediaPreviewSettings.shownIn(roomList.byId(roomId))
                                    ? item.emotes
                                    : []
                                )}
                              /></span
                            >
                          {/key}
                        {:else}
                          {i18n.t(item.encrypted ? 'inbox.encryptedMessage' : 'inbox.noPreview')}
                        {/if}
                      </p>
                    {/snippet}
                  </MessagePreview>
                </div>
              </div>
            {/each}
          {/snippet}
          {#snippet trailing()}
            {#if !read}
              <IconButton
                variant="ghost"
                size="small"
                disabled={marking}
                label={i18n.t('inbox.markRead', { room: name })}
                onclick={(event) => void markRead(group.items, event.currentTarget)}
                ><ChecksIcon /></IconButton
              >
            {/if}
          {/snippet}
        </InboxFeedRow>
      {/each}
    </ul>
  {/if}

  {#if feed.hasMore || (includeRead && feed.olderHistory)}
    <Button
      class="load-older"
      variant="ghost"
      size="small"
      disabled={feed.backfilling}
      onclick={() => void loadOlder()}
    >
      {i18n.t(feed.backfilling ? 'inbox.checking' : 'inbox.loadOlder')}
    </Button>
  {/if}
</section>

<MentionProfile
  bind:open={memberProfile.open}
  userId={memberProfile.userId}
  anchor={memberProfile.anchor}
  roomId={profileRoomId}
  member={null}
  profile={memberProfile.profile}
  pmp={memberProfile.pmp}
  failed={memberProfile.failed}
  onMatrixLink={(link, anchor) => handleMatrixLink(profileRoomId, link, anchor)}
/>

<style>
  section {
    display: grid;
    min-width: 0;
  }

  .controls,
  .filters,
  .categories {
    align-items: center;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
  }

  .controls {
    justify-content: space-between;
    margin-bottom: var(--space-300);
  }

  .filters {
    flex: 1 1 auto;
  }

  .controls :global(.mark-all) {
    margin-inline-start: auto;
  }

  .categories :global(.choice) {
    font-size: var(--font-size-body);
    gap: var(--space-200);
    min-height: 2.75rem;
    padding-inline: var(--space-400);
  }

  .count {
    background: var(--surface-var-container);
    border-radius: var(--radii-pill);
    color: var(--surface-var-on-container);
    font-size: var(--font-size-small);
    font-variant-numeric: tabular-nums;
    min-width: 1.25rem;
    padding-inline: var(--space-100);
    text-align: center;
  }

  .unread-dot {
    background: var(--supporter-red);
    border-radius: 50%;
    height: 0.5rem;
    width: 0.5rem;
  }

  .feed {
    background: var(--bg-container);
    border-block: var(--border-width) solid var(--bg-container-line);
    color: var(--bg-on-container);
    list-style: none;
    margin: 0;
    min-width: 0;
    padding: 0;
  }

  .room-name {
    font-weight: var(--font-weight-medium);
    overflow-wrap: anywhere;
  }

  :global(.read) .room-name {
    color: var(--surface-var-on-container);
    font-weight: var(--font-weight-normal);
  }

  .notification + .notification {
    border-block-start: var(--border-width) solid var(--bg-container-line);
    margin-block-start: var(--space-200);
    padding-block-start: var(--space-200);
  }

  .scrollable-preview {
    max-block-size: 12rem;
    min-width: 0;
    overflow: auto;
    overflow-wrap: anywhere;
    scrollbar-width: thin;
  }

  .scrollable-preview:global(.has-overflow) {
    overscroll-behavior-y: contain;
  }

  .scrollable-preview :global(mark.quoted-passage-highlight),
  .scrollable-preview :global(.formatted-body .inbox-mention-highlight) {
    background: var(--warn-container);
    border-radius: var(--radii-200);
    color: var(--warn-on-container);
  }

  .preview {
    font-size: var(--font-size-editor);
    margin: var(--space-100) 0;
  }

  .fallback-body {
    white-space: pre-wrap;
  }

  .empty {
    color: var(--surface-var-on-container);
    margin: 0;
    text-align: center;
  }

  .notice {
    color: var(--surface-var-on-container);
    display: grid;
    gap: var(--space-200);
    place-items: center;
  }

  .notice p {
    margin: 0;
  }

  :global(.load-older) {
    justify-self: center;
    margin-top: var(--space-300);
  }
</style>
