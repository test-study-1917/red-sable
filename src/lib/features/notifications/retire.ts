import {
  dismissNativeReadRoomNotifications,
  dismissNativeRoomNotifications,
} from '#lib/platform/native-notifications.js';

import type { LatestEventView } from '#src/generated/protocol';

import { isRingingCall, type PresentedAlertData } from './call-alert';
import { roomTag } from './tag';

export async function retireRoomAlerts(userId: string, roomIds: readonly string[]): Promise<void> {
  if (roomIds.length === 0) return;

  await Promise.all([
    dismissNativeRoomNotifications(userId, roomIds),
    closePresented(userId, new Set(roomIds)),
  ]);
}

const UNLISTED_GRACE_MS = 60_000;

export type ListedLatest = Pick<LatestEventView, 'event_id' | 'timestamp'> | null;

export async function retireReadAlerts(
  userId: string,
  rooms: ReadonlyMap<string, ListedLatest>
): Promise<void> {
  if (rooms.size === 0) return;

  await Promise.all([
    dismissNativeReadRoomNotifications(userId, [...rooms.keys()]),
    closePresented(userId, rooms),
  ]);
}

// Push delivery can beat room list sync. Give the list time to catch up.
export function listReached(latest: ListedLatest, eventId: string, postedAt: number): boolean {
  return (
    latest?.event_id === eventId ||
    (latest?.timestamp ?? 0) >= postedAt ||
    Date.now() - postedAt > UNLISTED_GRACE_MS
  );
}

async function closePresented(
  userId: string,
  rooms: ReadonlySet<string> | ReadonlyMap<string, ListedLatest>
): Promise<void> {
  if (typeof navigator === 'undefined' || !('serviceWorker' in navigator)) return;

  const registration = await navigator.serviceWorker.getRegistration().catch((error: unknown) => {
    console.debug('[sable notifications] service worker registration unavailable', error);
    return undefined;
  });
  if (registration === undefined || !('getNotifications' in registration)) return;

  const tags = new Set([...rooms.keys()].map((roomId) => roomTag(userId, roomId)));
  for (const notification of await registration.getNotifications()) {
    const data = notification.data as PresentedAlertData | undefined;
    if (isRingingCall(data)) continue;
    if (data?.userId !== undefined && data.userId !== userId) continue;
    if (typeof data?.roomId !== 'string') {
      if (tags.has(notification.tag)) notification.close();
      continue;
    }
    if (!rooms.has(data.roomId)) continue;
    if (
      'get' in rooms &&
      typeof data.eventId === 'string' &&
      typeof data.postedAt === 'number' &&
      !listReached(rooms.get(data.roomId) ?? null, data.eventId, data.postedAt)
    ) {
      continue;
    }
    notification.close();
  }
}
