import type { InboxCounts, InboxFilter, InboxItemView, Rpc } from '#src/generated/protocol';
import { createContext, untrack } from 'svelte';
import { SvelteSet } from 'svelte/reactivity';
import type { CoreClient } from '#lib/core/client.svelte.js';
import type { RoomList } from '#lib/rooms/room-list.svelte.js';
import { backfillSignal, NOTIFICATION_GROUP_LIMIT } from './inbox';

export type InboxFeedCommands = Pick<Rpc['notifications'], 'inbox' | 'backfillInbox'>;

// A sync burst can announce the same inbox through messages, receipts and counts.
// Keep the first update responsive and always read again after the last change.
export class InboxRefresh {
  #running = false;
  #pending = false;
  #disposed = false;
  #timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly load: () => Promise<void>) {}

  get current(): boolean {
    return !this.#disposed && !this.#pending;
  }

  request(reason: 'initial' | 'change' = 'change'): void {
    if (this.#disposed) return;
    if (this.#running || this.#timer !== undefined) {
      this.#pending = true;
      return;
    }
    this.#pending = false;
    this.#running = true;
    if (reason === 'change') {
      this.#timer = setTimeout(() => {
        this.#timer = undefined;
        if (this.#pending) this.request();
      }, 200);
    }
    void this.load().finally(() => {
      this.#running = false;
      if (this.#pending) this.request();
    });
  }

  dispose(): void {
    this.#disposed = true;
    clearTimeout(this.#timer);
  }
}

export class InboxFeed {
  items = $state.raw<InboxItemView[]>([]);
  counts = $state.raw<InboxCounts>({
    all: 0,
    total: 0,
    replies: 0,
    mentions: 0,
    threads: 0,
    direct: false,
    room_messages: false,
    room_events: false,
  });
  hasMore = $state(false);
  loaded = $state(false);
  backfilling = $state(false);
  checked = $state(false);
  olderHistory = $state(true);
  #loadFailed = $state(false);
  #backfillFailed = $state(false);
  failed = $derived(this.#loadFailed || this.#backfillFailed);
  #revision = 0;
  #rerun: boolean[] = [];
  #running: Promise<void> | null = null;
  #disposed = false;

  get loadFailed(): boolean {
    return this.#loadFailed;
  }

  get backfillFailed(): boolean {
    return this.#backfillFailed;
  }

  /** A feed for `roomId` counts `limit` in events instead of rooms. */
  constructor(
    private readonly commands: InboxFeedCommands,
    private readonly roomId: string | null = null,
    private readonly focused = false
  ) {}

  async load(filter: InboxFilter, includeRead: boolean, limit: number, query = ''): Promise<void> {
    if (this.#disposed) return;
    const revision = ++this.#revision;
    try {
      let queryLimit =
        this.roomId === null && !this.focused ? limit * NOTIFICATION_GROUP_LIMIT : limit;
      for (;;) {
        const page = await this.commands.inbox({
          filter,
          include_read: includeRead,
          limit: queryLimit,
          before_ts: null,
          room_id: this.roomId,
          query: query === '' ? null : query,
          ...(this.focused ? { focused: true } : {}),
        });
        if (revision !== this.#revision) return;
        if (this.roomId !== null || this.focused) {
          this.items = page.items;
          this.hasMore = page.has_more;
          if (page.counts) this.counts = page.counts;
          break;
        }
        const groups = new SvelteSet(page.items.map((item) => item.room_id)).size;
        if (page.has_more && groups < limit && page.items.length >= queryLimit) {
          queryLimit *= 2;
          continue;
        }
        this.items = page.items;
        this.hasMore = page.has_more || groups > limit;
        break;
      }
      this.#loadFailed = false;
    } catch (error) {
      if (revision !== this.#revision) return;
      console.warn('[sable inbox] loading notifications failed', error);
      this.#loadFailed = true;
    } finally {
      if (revision === this.#revision) this.loaded = true;
    }
  }

  backfill(includeRead: boolean): Promise<void> {
    if (this.#disposed) return Promise.resolve();
    if (this.#running) {
      if (!this.#rerun.includes(includeRead)) this.#rerun.push(includeRead);
      return this.#running;
    }
    this.#running = this.#backfill(includeRead).finally(() => {
      this.#running = null;
    });
    return this.#running;
  }

  dispose(): void {
    this.#disposed = true;
    this.#revision += 1;
    this.#rerun = [];
  }

  async #backfill(includeRead: boolean, hadFailure = false): Promise<void> {
    this.backfilling = true;
    try {
      let more: boolean;
      do {
        const page = await this.commands.backfillInbox({
          include_read: includeRead,
          room_id: this.roomId,
        });
        if (includeRead) this.olderHistory = page.has_more;
        more = !includeRead && page.has_more;
      } while (more && !this.#disposed);
    } catch (error) {
      console.warn('[sable inbox] backfilling notifications failed', error);
      hadFailure = true;
    } finally {
      this.#backfillFailed = hadFailure;
      this.backfilling = false;
      this.checked = true;
    }
    const rerun = this.#rerun.shift();
    if (rerun !== undefined && !this.#disposed) {
      await this.#backfill(rerun, hadFailure);
    }
  }
}

const [useUnreadInboxBackfill, setUnreadInboxBackfill] = createContext<() => InboxFeed | null>();
export { useUnreadInboxBackfill };

export function provideUnreadInboxBackfill(core: CoreClient, roomList: RoomList): void {
  let feed = $state.raw<InboxFeed | null>(null);
  const signal = $derived(backfillSignal(roomList.rooms));
  setUnreadInboxBackfill(() => feed);
  $effect(() => {
    void core.accountRevision;
    if (core.status !== 'ready' || !core.session) {
      feed = null;
      return;
    }
    const current = new InboxFeed(core.rpc.notifications);
    feed = current;
    $effect(() => {
      if (signal !== '[]') untrack(() => void current.backfill(false));
    });
    return () => {
      current.dispose();
    };
  });
}
