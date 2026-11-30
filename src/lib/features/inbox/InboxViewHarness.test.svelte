<script lang="ts">
  import { useCoreClient } from '#lib/core/context.js';
  import { EventItems, provideEventItems } from '../room/messages/event-items.svelte.js';
  import { RoomScopes, provideRoomScopes } from '../room/messages/message-scope.svelte.js';
  import { useRoomList } from '#lib/rooms/room-list.svelte.js';
  import { provideUnreadInboxBackfill } from './inbox-feed.svelte.js';
  import InboxView from './InboxView.svelte';

  let { showInbox = true }: { showInbox?: boolean } = $props();

  const core = useCoreClient();
  provideUnreadInboxBackfill(core, useRoomList());
  provideEventItems(new EventItems(core.rpc.timeline, () => core.session?.user_id ?? null));
  provideRoomScopes(new RoomScopes(core));
</script>

{#if showInbox}
  <InboxView />
{/if}
