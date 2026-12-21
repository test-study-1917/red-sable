import type { CoreEvent, NotificationView, RoomListItemView } from '#src/generated/protocol';

import { createContext } from 'svelte';

import type { CoreClient } from '#lib/core/client.svelte.js';
import { appName, faviconUrl } from '#lib/deployment/brand.js';
import { recordDebugLog } from '#lib/observability/debug-log.svelte.js';
import { electronBridge } from '#lib/platform/electron.js';
import { deliversWebPush } from '#lib/platform/notifications.js';
import {
  dismissNativeRoomNotifications,
  watchNativePushMessages,
} from '#lib/platform/native-notifications.js';
import { hasUnread, roomNotifications, type RoomUnread } from '#lib/rooms/unread.js';
import { preferences } from '#lib/settings/preferences.svelte.js';
import { loadMediaUrl } from '#lib/ui/media-url.js';

import { parsePushPayload, webPushValidation } from '#lib/notifications/push-payload.js';
import { isRingingCall, type PresentedAlertData } from './call-alert';
import { InAppBanners, showsBanner, type Banner } from './in-app-banners.svelte';
import { performNotificationAction } from './native-actions';
import { streamerMode } from '#lib/privacy/streamer-mode.svelte.js';
import { body, enabled, hidesNotificationDetails, suppressesNotifications, title } from './present';
import { type ListedLatest, listReached, retireReadAlerts, retireRoomAlerts } from './retire';
import { playNotificationSound } from './sound';
import { roomTag } from './tag';

export const settingsChanges = $state({ version: 0 });

export const [useNotificationCenter, provideNotificationCenter] =
  createContext<NotificationCenter>();

const AVATAR_SIZE = 96;
const POSTED_RETIRE_DELAY_MS = 1000;
type OpenRoom = (roomId: string, eventId: string | null) => void;

export class NotificationCenter {
  readonly banners = new InAppBanners();
  private stopEvents: (() => void) | null = null;
  private stopNativePush: (() => void) | null = null;
  private nativePushGeneration = 0;
  private client: CoreClient | null = null;
  private open: OpenRoom | null = null;
  private reading: string | null = null;
  private retirePosted: ReturnType<typeof setTimeout> | undefined;
  private rooms: readonly RoomListItemView[] = [];
  private unreadFor: RoomUnread = roomNotifications;
  /* eslint-disable svelte/prefer-svelte-reactivity -- a write from a notification would subscribe whichever effect is running */
  private readonly pushed = new Map<string, string>();
  private readonly pendingAlerts = new Set<{ roomId: string }>();
  private readonly retired = new Set<string>();
  private readonly unlisted = new Map<string, { eventId: string; shownAt: number }>();
  private readRooms = new Map<string, ListedLatest>();
  private readonly invites = new Map<string, boolean>();
  private readonly presented = new Map<string, Notification[]>();
  private readonly callAlerts = new Map<
    string,
    { timer: ReturnType<typeof setTimeout>; shown: Promise<() => void> }
  >();
  /* eslint-enable svelte/prefer-svelte-reactivity */

  start(core: CoreClient, open: OpenRoom): void {
    this.pendingAlerts.clear();
    for (const id of this.callAlerts.keys()) this.closeCall(id);
    void closeExpiredCalls().catch(failed('closing expired calls'));
    this.stopEvents?.();
    this.stopNativePush?.();
    this.client = core;
    this.open = open;
    this.stopEvents = core.subscribeEvents((event) => {
      if (event.type === 'notification_settings_changed') {
        settingsChanges.version += 1;
        return;
      }
      if (event.type === 'notification') this.present(event.notification);
      if (event.type === 'incoming_call') this.showCall(event);
      if (event.type === 'incoming_call_ended') this.closeCall(event.notification_event_id);
    });
    const generation = ++this.nativePushGeneration;
    void watchNativePushMessages((message) => {
      const validation = webPushValidation(message.message);
      if (validation !== null) {
        if (message.nativeActivation) return;
        void core.rpc.push
          .ackWebPusher({ app_id: validation.app_id, ack_token: validation.ack_token })
          .catch(failed('acknowledging web pusher'));
        return;
      }
      this.retirePush(message.message);
    })
      .then((stop) => {
        if (generation === this.nativePushGeneration) this.stopNativePush = stop;
        else stop();
      })
      .catch(failed('watching native push'));
  }

  stop(): void {
    for (const id of this.callAlerts.keys()) this.closeCall(id);
    this.stopEvents?.();
    this.stopEvents = null;
    this.stopNativePush?.();
    this.stopNativePush = null;
    this.nativePushGeneration += 1;
    clearTimeout(this.retirePosted);
    this.retirePosted = undefined;
    this.readRooms.clear();
    this.rooms = [];
    this.pushed.clear();
    this.client = null;
    this.open = null;
    this.reading = null;
    this.pendingAlerts.clear();
    this.retired.clear();
    this.unlisted.clear();
    this.invites.clear();
    this.presented.clear();
    this.banners.clear();
  }

  hidePreviews(): void {
    if (suppressesNotifications()) this.pendingAlerts.clear();
    this.banners.clear();
    for (const id of this.callAlerts.keys()) this.closeCall(id);
    for (const shown of this.presented.values()) {
      for (const notification of [...shown]) notification.close();
    }
    this.presented.clear();
  }

  openBanner(banner: Banner): void {
    this.banners.dismiss(banner.roomId);
    this.open?.(banner.roomId, banner.eventId);
  }

  async replyToBanner(banner: Banner, text: string): Promise<void> {
    const core = this.client;
    if (core?.session?.user_id !== banner.userId) throw new Error('banner account unavailable');
    await performNotificationAction(core, {
      actionId: 'sable-reply',
      userId: banner.userId,
      roomId: banner.roomId,
      eventId: banner.eventId,
      text,
    });
    this.banners.dismiss(banner.roomId);
  }

  private showCall(event: Extract<CoreEvent, { type: 'incoming_call' }>): void {
    const remaining = event.expires_at_ms - Date.now();
    if (!enabled() || remaining <= 0 || this.callAlerts.has(event.notification_event_id)) return;
    const open = this.open;
    const userId = this.client?.session?.user_id;
    const tag = `${roomTag(userId, event.room_id)}:${event.notification_event_id}`;
    const options: NotificationOptions = {
      body: event.ring ? 'Incoming call' : 'Call started',
      tag,
      silent: true,
      data: {
        roomId: event.room_id,
        userId,
        eventId: null,
        call: true,
        callEventId: event.notification_event_id,
        callExpiresAtMs: event.expires_at_ms,
      },
    };
    // eslint-disable-next-line no-restricted-properties -- no profile here
    const sender = event.sender_name ?? event.room_name ?? event.sender;
    const name =
      preferences.notificationContent && !hidesNotificationDetails() ? sender : appName();
    const timer = setTimeout(() => {
      this.closeCall(event.notification_event_id);
    }, remaining);
    const shown = callBanner(
      name,
      options,
      () => {
        focusWindow();
        open?.(event.room_id, null);
        this.closeCall(event.notification_event_id);
      },
      () =>
        this.callAlerts.get(event.notification_event_id)?.timer === timer &&
        event.expires_at_ms > Date.now()
    ).catch((error: unknown) => {
      failed('showing incoming call')(error);
      return () => {};
    });
    this.callAlerts.set(event.notification_event_id, { timer, shown });
  }

  private closeCall(id: string): void {
    const userId = this.client?.session?.user_id;
    if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator) {
      void navigator.serviceWorker
        .getRegistration()
        .then(async (registration) => {
          for (const notification of (await registration?.getNotifications()) ?? []) {
            const data = notification.data as
              | { call?: boolean; callEventId?: string; eventId?: string; userId?: string }
              | undefined;
            if (data?.call && (data.callEventId ?? data.eventId) === id && data.userId === userId)
              notification.close();
          }
        })
        .catch(failed('closing incoming call'));
    }
    const alert = this.callAlerts.get(id);
    if (!alert) return;
    this.callAlerts.delete(id);
    clearTimeout(alert.timer);
    void alert.shown.then((close) => {
      close();
    });
  }

  readRoom(roomId: string | null): void {
    if (this.reading === roomId) return;
    this.reading = roomId;

    void this.client?.rpc.session
      .setReadRoom({ room_id: roomId })
      .catch(failed('setting read room'));
    if (roomId !== null) this.settle(roomId);
  }

  retireRead(rooms: readonly RoomListItemView[], unreadFor: RoomUnread = roomNotifications): void {
    this.rooms = rooms;
    this.unreadFor = unreadFor;
    // eslint-disable-next-line svelte/prefer-svelte-reactivity -- collected for one batched retire, never rendered
    const settled = new Set<string>();
    for (const [roomId, appeared] of this.invites) {
      const room = rooms.find((item) => item.room_id === roomId);
      if (room?.state === 'invited') {
        this.invites.set(roomId, true);
        continue;
      }
      if (room !== undefined || appeared) {
        settled.add(roomId);
        if (room === undefined) this.readRooms.set(roomId, null);
      }
    }

    for (const room of rooms) {
      this.readRooms.delete(room.room_id);
      if (room.state === 'invited') continue;
      if (hasUnread(unreadFor(room))) {
        this.unlisted.delete(room.room_id);
        this.retired.delete(room.room_id);
        this.pushed.delete(room.room_id);
        continue;
      }
      if (this.awaitingList(room)) continue;

      this.readRooms.set(room.room_id, room.latest_event);
      if (this.readThrough(room, this.pushed.get(room.room_id))) {
        this.pushed.delete(room.room_id);
        settled.add(room.room_id);
        continue;
      }
      if (this.retired.has(room.room_id)) continue;
      settled.add(room.room_id);
    }

    if (!preferences.clearNotificationsOnRead) {
      for (const roomId of settled) this.forget(roomId);
      this.readRooms.clear();
      return;
    }

    // Only the batched pass knows which posted events the room list has reached.
    this.retireAll([...settled], dismissNativeRoomNotifications);
    this.retirePostedAlerts();
  }

  private awaitingList(room: RoomListItemView): boolean {
    const pending = this.unlisted.get(room.room_id);
    if (pending === undefined) return false;
    if (!listReached(room.latest_event, pending.eventId, pending.shownAt)) return true;
    this.unlisted.delete(room.room_id);
    return false;
  }

  private retirePostedAlerts(): void {
    if (this.readRooms.size === 0) return;
    this.retirePosted ??= setTimeout(() => {
      this.retirePosted = undefined;
      const readRooms = this.readRooms;
      // eslint-disable-next-line svelte/prefer-svelte-reactivity -- handed to one retire, never rendered
      this.readRooms = new Map();
      const userId = this.client?.session?.user_id;
      if (userId === undefined) return;
      void retireReadAlerts(userId, readRooms).catch(failed('retiring read alerts'));
    }, POSTED_RETIRE_DELAY_MS);
  }

  private settle(roomId: string): void {
    if (!preferences.clearNotificationsOnRead) {
      this.forget(roomId);
      return;
    }
    this.retireAll([roomId]);
  }

  private forget(roomId: string): void {
    this.banners.dismiss(roomId);
    this.unlisted.delete(roomId);
    this.retired.add(roomId);
    this.invites.delete(roomId);
  }

  private retireAll(roomIds: readonly string[], dismiss = retireRoomAlerts): void {
    if (roomIds.length === 0) return;
    for (const alert of this.pendingAlerts) {
      if (roomIds.includes(alert.roomId)) this.pendingAlerts.delete(alert);
    }
    for (const roomId of roomIds) {
      this.forget(roomId);
      const shown = this.presented.get(roomId);
      if (shown === undefined) continue;
      for (const notification of [...shown]) notification.close();
      this.presented.delete(roomId);
    }

    const userId = this.client?.session?.user_id;
    if (userId === undefined) return;
    void dismiss(userId, roomIds).catch(failed('retiring room alerts'));
  }

  present(view: NotificationView): void {
    this.retired.delete(view.room_id);
    if (view.event_id === null) {
      this.invites.set(view.room_id, this.invites.get(view.room_id) ?? false);
    }
    if (view.event_id !== null && this.reading !== view.room_id) {
      this.unlisted.set(view.room_id, { eventId: view.event_id, shownAt: Date.now() });
    }

    const allowed = soundsAllowed();
    const chime =
      view.noisy !== false &&
      preferences.notificationSounds &&
      !streamerMode.mutesSounds &&
      allowed;
    recordDebugLog('debug', 'notification', 'sound', chime ? 'chime' : 'silent', {
      noisy: view.noisy,
      sounds: preferences.notificationSounds,
      allowed,
      mention: view.mention,
      direct: view.is_direct,
      encrypted: view.encrypted,
    });
    if (chime) {
      void playNotificationSound('notification').catch((error: unknown) => {
        console.warn('[sable notification sound] failed', error);
      });
    }

    if (this.reading === view.room_id || suppressesNotifications()) return;
    if (showsBanner(view)) {
      this.banners.show(view);
      return;
    }
    if (!enabled()) return;

    // A later message can arrive in the same room while the previous avatar is loading.
    const alert = { roomId: view.room_id };
    this.pendingAlerts.add(alert);
    void this.show(view, () => this.pendingAlerts.has(alert) && enabled())
      .catch(failed('showing notification'))
      .finally(() => {
        this.pendingAlerts.delete(alert);
      });
  }

  private retirePush(raw: string): void {
    const notification = parsePushPayload(raw);
    if (!notification || notification.room_id === null) return;
    const roomId = notification.room_id;
    const userId = notification.user_id;
    if (userId !== null && userId !== this.client?.session?.user_id) {
      if (notification.unread === 0) {
        void retireRoomAlerts(userId, [roomId]).catch(failed('retiring room alerts'));
      }
      return;
    }
    if (notification.unread === 0 || this.reading === roomId) {
      this.retireAll([roomId]);
      return;
    }
    if (notification.event_id === null) return;

    const room = this.rooms.find((item) => item.room_id === roomId);
    if (room !== undefined && this.readThrough(room, notification.event_id)) this.settle(roomId);
    else this.pushed.set(roomId, notification.event_id);
  }

  private readThrough(room: RoomListItemView, eventId: string | undefined): boolean {
    return (
      eventId !== undefined &&
      room.latest_event?.event_id === eventId &&
      !hasUnread(this.unreadFor(room))
    );
  }

  private async show(view: NotificationView, current: () => boolean): Promise<void> {
    const core = this.client;
    const open = this.open;
    if (core === null || open === null) return;

    const icon = hidesNotificationDetails() ? fallbackIcon() : await avatar(core, view);
    if (!current()) return;
    const options = () => ({
      body: body(view),
      tag:
        view.event_id === null
          ? roomTag(view.user_id, view.room_id)
          : `${roomTag(view.user_id, view.room_id)}:${view.event_id}`,
      icon: hidesNotificationDetails() ? fallbackIcon() : icon,
      silent: true,
    });
    const fromWorker = async () => {
      if (!('serviceWorker' in navigator)) return;
      const registration = await navigator.serviceWorker.getRegistration();
      if (!current()) return;
      await registration?.showNotification(title(view), {
        ...options(),
        data: {
          roomId: view.room_id,
          userId: view.user_id,
          eventId: view.event_id,
          postedAt: Date.now(),
        },
      });
    };
    if (deliversWebPush()) {
      await fromWorker();
      return;
    }
    let notification: Notification;
    try {
      notification = new Notification(title(view), options());
    } catch {
      await fromWorker();
      return;
    }
    const electron = electronBridge();
    if (electron && electron.platform !== 'darwin') electron.requestAttention();

    notification.addEventListener('click', () => {
      focusWindow();
      notification.close();
      open(view.room_id, view.event_id);
    });
    const shown = this.presented.get(view.room_id) ?? [];
    shown.push(notification);
    notification.addEventListener('close', () => {
      const index = shown.indexOf(notification);
      if (index !== -1) shown.splice(index, 1);
      if (shown.length === 0 && this.presented.get(view.room_id) === shown) {
        this.presented.delete(view.room_id);
      }
    });
    this.presented.set(view.room_id, shown);
  }
}

function focusWindow(): void {
  const electron = electronBridge();
  if (electron) {
    electron.showWindow();
    return;
  }
  globalThis.focus();
}

async function avatar(core: CoreClient, view: NotificationView): Promise<string> {
  const source = view.sender_avatar_url ?? view.room_avatar_url;
  if (source === null) return fallbackIcon();

  return loadMediaUrl(core, source, AVATAR_SIZE, AVATAR_SIZE).catch((error: unknown) => {
    failed('loading notification avatar')(error);
    return fallbackIcon();
  });
}

async function callBanner(
  title: string,
  options: NotificationOptions,
  open: () => void,
  current: () => boolean
): Promise<() => void> {
  try {
    const notification = new Notification(title, options);
    notification.addEventListener('click', open);
    return () => {
      notification.close();
    };
  } catch {
    const registration = await navigator.serviceWorker.getRegistration();
    if (!current() || !enabled()) return () => {};
    await registration?.showNotification(hidesNotificationDetails() ? appName() : title, options);
    return () => {
      void registration
        ?.getNotifications({ tag: options.tag })
        .then((notifications) => {
          for (const notification of notifications) notification.close();
        })
        .catch(failed('closing incoming call'));
    };
  }
}

async function closeExpiredCalls(): Promise<void> {
  if (typeof navigator === 'undefined' || !('serviceWorker' in navigator)) return;
  const registration = await navigator.serviceWorker.getRegistration();
  if (!registration || !('getNotifications' in registration)) return;
  for (const notification of await registration.getNotifications()) {
    const data = notification.data as PresentedAlertData | undefined;
    if (data?.call && !isRingingCall(data)) notification.close();
  }
}

const fallbackIcon = (): string => faviconUrl() ?? '/icons/logo-192x192.png';

function failed(what: string): (error: unknown) => void {
  return (error) => {
    console.debug(`[sable notifications] ${what} failed`, error);
  };
}

function soundsAllowed(): boolean {
  if (preferences.backgroundNotificationSounds) return true;
  return typeof document !== 'undefined' && document.hasFocus();
}
