<script lang="ts">
  import { setContext } from 'svelte';
  import CaretLeftIcon from 'phosphor-svelte/lib/CaretLeftIcon';
  import { i18n } from '#lib/i18n.js';
  import type { ThreadRoots } from '#lib/rooms/thread-roots.svelte.js';
  import {
    HISTORY_EXPORT_CONTEXT,
    type RoomHistoryExportContext,
  } from './room-history-export-context.js';
  import type { RoomListItemView, TimelineItemView } from '#src/generated/protocol';
  import type { MatrixLink } from '#lib/rooms/matrix-link.js';
  import type { RoomMemberLoader } from '#lib/rooms/room-members.svelte.js';
  import RoomAttachmentsPanel from './RoomAttachmentsPanel.svelte';
  import AttachmentReader from './media/AttachmentReader.svelte';
  import RoomMembersPanel from './RoomMembersPanel.svelte';
  import RoomNotificationsPanel from './RoomNotificationsPanel.svelte';
  import RoomSearchPanel from './RoomSearchPanel.svelte';
  import RoomThreadsPanel from './RoomThreadsPanel.svelte';
  import RoomWidgetsPanel from './RoomWidgetsPanel.svelte';
  import type { RoomPanels } from './room-panels.svelte.js';
  import type { RoomSession } from './room-session.svelte.js';
  import { scopedSearchQuery } from './room-navigation.js';

  interface Props {
    panels: RoomPanels;
    room: RoomListItemView | undefined;
    roomId: string;
    roomName: string;
    historyItems: readonly TimelineItemView[];
    historyReachesStart: boolean;
    historyReachesLatest: boolean;
    onReadHistoryPage: RoomHistoryExportContext['readPage'];
    onReadHistoryCache: RoomHistoryExportContext['readCache'];
    onReadHistoryAttachments: RoomHistoryExportContext['readAttachments'];
    onClearHistoryCache: RoomHistoryExportContext['clearCache'];
    onJumpToHistoryMessage: (eventId: string) => void;
    autoOpenWidgetId?: string | null;
    onActiveWidgetChange?: (widgetId: string | null) => void;
    desktop: boolean;
    keepReader: boolean;
    threads: ThreadRoots;
    memberLoader: RoomMemberLoader;
    roomSession: RoomSession;
    canManageWidgets: boolean;
    onOpenThread: (rootEventId: string) => void;
    onJump: (eventId: string) => void;
    onJumpToDocumentMessage: (roomId: string, eventId: string) => void;
    onResumeDocument: () => void;
    onMatrixLink: (link: MatrixLink, anchor: HTMLAnchorElement) => void;
    onMemberProfile: (userId: string, anchor: HTMLElement) => void;
  }

  let {
    panels,
    room,
    roomId,
    roomName,
    historyItems,
    historyReachesStart,
    historyReachesLatest,
    onReadHistoryPage,
    onReadHistoryCache,
    onReadHistoryAttachments,
    onClearHistoryCache,
    onJumpToHistoryMessage,
    autoOpenWidgetId = null,
    onActiveWidgetChange,
    desktop,
    keepReader,
    threads,
    memberLoader,
    roomSession,
    canManageWidgets,
    onOpenThread,
    onJump,
    onJumpToDocumentMessage,
    onResumeDocument,
    onMatrixLink,
    onMemberProfile,
  }: Props = $props();
  setContext(HISTORY_EXPORT_CONTEXT, {
    roomId: () => roomId,
    roomName: () => roomName,
    timelineItems: () => historyItems,
    reachesStart: () => historyReachesStart,
    reachesLatest: () => historyReachesLatest,
    members: () => memberLoader.members,
    readPage: (params) => onReadHistoryPage(params),
    readCache: (params) => onReadHistoryCache(params),
    readAttachments: (params) => onReadHistoryAttachments(params),
    clearCache: (params) => onClearHistoryCache(params),
    jumpToMessage: (eventId: string) => onJumpToHistoryMessage(eventId),
  } satisfies RoomHistoryExportContext);
</script>

{#if panels.threadsOpen}
  <RoomThreadsPanel
    {roomId}
    {threads}
    members={memberLoader.members}
    modal={!desktop}
    {onOpenThread}
    onClose={() => {
      panels.closeThreads(desktop);
    }}
  />
{/if}

{#if panels.searchOpen}
  {#key roomId}
    <RoomSearchPanel
      query={scopedSearchQuery('in', room, roomId)}
      modal={!desktop}
      onClose={() => (panels.searchOpen = false)}
    />
  {/key}
{/if}

{#if panels.notificationsOpen}
  {#key roomId}
    <RoomNotificationsPanel
      {roomId}
      members={memberLoader.members}
      modal={!desktop}
      {onJump}
      onClose={() => (panels.notificationsOpen = false)}
    />
  {/key}
{/if}

{#if panels.document}
  {@const document = panels.document}
  {#key document}
    <AttachmentReader
      {...document}
      onJump={(eventId) => onJumpToDocumentMessage(document.roomId, eventId)}
      modal={!desktop}
      canCompose={document.roomId === roomId}
      onClose={() => panels.closeDocument()}
    />
  {/key}
{/if}

{#if panels.attachmentsOpen}
  <RoomAttachmentsPanel
    {roomId}
    members={memberLoader.members}
    modal={!desktop}
    {onJump}
    {onMatrixLink}
    onClose={() => (panels.attachmentsOpen = false)}
  />
{/if}

<RoomMembersPanel {panels} {roomId} {desktop} {memberLoader} {roomSession} {onMemberProfile} />

<RoomWidgetsPanel
  {autoOpenWidgetId}
  {onActiveWidgetChange}
  {panels}
  {roomId}
  {desktop}
  {memberLoader}
  {roomSession}
  canManage={canManageWidgets}
/>

{#if keepReader && panels.documents.current && !panels.document}
  {@const label = i18n.t('reader.resume', { file: panels.documents.current.file.filename })}
  <button
    class="resume-reader"
    type="button"
    aria-label={label}
    title={label}
    onclick={onResumeDocument}
  >
    <CaretLeftIcon aria-hidden="true" />
  </button>
{/if}

<style>
  .resume-reader {
    background: var(--bg-container);
    border-inline-start: var(--border-width) solid var(--bg-container-line);
    color: var(--bg-on-container);
    flex: 0 0 1.75rem;
    inline-size: 1.75rem;
  }

  .resume-reader:hover {
    background: var(--bg-container-hover);
  }
</style>
