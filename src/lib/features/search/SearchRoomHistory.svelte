<script lang="ts">
  import { setContext } from 'svelte';
  import { goto } from '$app/navigation';
  import { useCoreClient } from '#lib/core/context.js';
  import { afterOverlayPops } from '#lib/platform/overlay-back.svelte.js';
  import { roomSectionPath } from '#lib/rooms/permalink.js';
  import { useRoomList } from '#lib/rooms/room-list.svelte.js';
  import { activeRoomTimeline } from '#lib/rooms/timeline.svelte.js';
  import { preferences } from '#lib/settings/preferences.svelte.js';
  import RoomHistoryExportTools from '../room/RoomHistoryExportTools.svelte';
  import {
    HISTORY_EXPORT_CONTEXT,
    type RoomHistoryExportContext,
  } from '../room/room-history-export-context.js';

  let { initialRoomId }: { initialRoomId?: string } = $props();
  const core = useCoreClient();
  const roomList = useRoomList();
  let selectedRoomId = $state<string>();
  const roomId = $derived(selectedRoomId ?? initialRoomId ?? '');
  const rooms = $derived(
    roomList.rooms
      .filter((room) => room.state === 'joined' && room.room_kind !== 'space')
      .map((room) => ({ id: room.room_id, name: roomList.labelFor(room.room_id) }))
      .sort((a, b) => a.name.localeCompare(b.name))
  );
  const timeline = activeRoomTimeline(core).timeline;
  const servesRoom = () => timeline.serves(roomId, preferences.showHiddenEvents);

  function jump(room: string, event: string): void {
    // eslint-disable-next-line svelte/no-navigation-without-resolve -- roomSectionPath resolves the target
    void afterOverlayPops().then(() => goto(roomSectionPath(roomList.rooms, room, event)));
  }

  setContext(HISTORY_EXPORT_CONTEXT, {
    roomId: () => roomId,
    roomName: () => roomList.labelFor(roomId),
    timelineItems: () => timeline.loadedItems(roomId, preferences.showHiddenEvents),
    reachesStart: () => servesRoom() && timeline.backwardPagination === 'end',
    reachesLatest: () => servesRoom() && timeline.reachesLatest,
    members: () => [],
    readPage: (params) => core.rpc.timeline.historyPage(params),
    readCache: (params) => core.rpc.timeline.historyCache(params),
    readAttachments: (params) => core.rpc.timeline.historyAttachments(params),
    clearCache: (params) => core.rpc.timeline.historyClear(params),
    jumpToMessage: (eventId) => jump(roomId, eventId),
  } satisfies RoomHistoryExportContext);
</script>

<RoomHistoryExportTools
  browserBack
  scope={{
    rooms,
    selectRoom: (id) => (selectedRoomId = id),
    readLocal: (params) => core.rpc.timeline.historyLocal(params),
    roomName: (id) => roomList.labelFor(id),
    jump,
  }}
/>
