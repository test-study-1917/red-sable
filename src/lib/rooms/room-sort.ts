import type { RoomListItemView } from '#src/generated/protocol';

export type RoomSort = 'recent' | 'unread-first' | 'name-asc' | 'name-desc';

export const ROOM_SORTS: readonly RoomSort[] = ['recent', 'unread-first', 'name-asc', 'name-desc'];

export const ROOM_SORT_LABELS: Record<RoomSort, string> = {
  recent: 'nav.sortRecent',
  'unread-first': 'nav.sortUnreadFirst',
  'name-asc': 'common.sortNameAsc',
  'name-desc': 'common.sortNameDesc',
};

export function compareLatestMessage(left: RoomListItemView, right: RoomListItemView): number {
  return (right.latest_event?.timestamp ?? -1) - (left.latest_event?.timestamp ?? -1);
}
