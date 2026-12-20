import { untrack } from 'svelte';

import type { CoreClient } from '#lib/core/client.svelte.js';
import { InboxFeed, InboxRefresh } from '#lib/features/inbox/inbox-feed.svelte.js';
import { timelineMentions } from '#lib/features/inbox/inbox.js';
import { firstRoomSettled } from '#lib/rooms/first-room-gate.js';

const UNREAD_MENTION_LIMIT = 1000;

export class RoomUnreadMentions {
  #feed: InboxFeed;
  #refresh: InboxRefresh;
  #highlight: number | undefined;
  ids: string[];

  constructor(
    core: Pick<CoreClient, 'rpc' | 'subscribeEvents'>,
    roomId: () => string,
    highlight: () => number | undefined
  ) {
    this.#feed = $derived(new InboxFeed(core.rpc.notifications, roomId()));
    this.#refresh = $derived.by(() => {
      const feed = this.#feed;
      return new InboxRefresh(() => feed.load('mentions', false, UNREAD_MENTION_LIMIT));
    });
    this.ids = $derived(timelineMentions(this.#feed.items));
    $effect(() => {
      const feed = this.#feed;
      const refresh = this.#refresh;
      this.#highlight = untrack(highlight);
      let disposed = false;
      void firstRoomSettled.then(() => {
        if (disposed) return;
        refresh.request('initial');
        void feed.backfill(false).then(() => {
          refresh.request('initial');
        });
      });
      const stop = core.subscribeEvents((event) => {
        if (event.type === 'inbox_changed') refresh.request();
      });
      return () => {
        disposed = true;
        stop();
        refresh.dispose();
        feed.dispose();
      };
    });
    // Reading clears mentions without an inbox event, so reload when the room's count moves.
    $effect(() => {
      const count = highlight();
      if (count === this.#highlight) return;
      this.#highlight = count;
      untrack(() => this.#refresh).request();
    });
  }
}
