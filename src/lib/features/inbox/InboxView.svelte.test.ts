// @vitest-environment happy-dom

import { render, screen } from '@testing-library/svelte';
import { userEvent } from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import type { InboxItemView, RoomPermissionsView, RoomListItemView } from '#src/generated/protocol';
import type { CoreClient } from '#lib/core/client.svelte.js';

vi.mock('$app/state', () => import('#lib/test-support/app-state.js'));
vi.mock('$app/navigation', () => import('#lib/test-support/app-navigation.js'));
vi.mock('#lib/core/context.js');
vi.mock('#lib/rooms/bookmarks.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useBookmarks: () => ({ entries: [], load: () => Promise.resolve() }),
}));
vi.mock('#lib/rooms/room-list.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<object>()),
  useRoomList: () => roomList,
}));

import { core } from '#lib/core/__mocks__/context.js';
import { RoomList } from '#lib/rooms/room-list.svelte.js';
import { goto } from '#lib/test-support/app-navigation.js';
import { visit } from '#lib/test-support/app-state.js';
import { withCounts } from '#lib/rooms/summary-fixtures.js';
import InboxViewHarness from './InboxViewHarness.test.svelte';

const roomList = new RoomList(core as unknown as CoreClient);
const room = withCounts({
  room_id: '!room:example.org',
  name: 'Room',
  state: 'joined',
  join_rule: 'knock',
  unread: 0,
  notifying: 0,
  highlight: 0,
  marked_unread: false,
} as RoomListItemView);

Object.assign(core.rpc.members, {
  joinRequests: vi.fn(() =>
    Promise.resolve({
      rooms: [
        {
          room_id: room.room_id,
          permissions: {
            can_invite: true,
            can_kick: true,
            own_power_level: 100,
          } as RoomPermissionsView,
          members: [
            {
              user_id: '@alice:example.org',
              display_name: 'Alice',
              power_level: 0,
              membership: 'knock',
            },
          ],
        },
      ],
      failed: false,
    })
  ),
});
Object.assign(core.rpc.notifications, {
  inbox: vi.fn(() => Promise.resolve({ items: [], has_more: false })),
  backfillInbox: vi.fn(() => Promise.resolve({ recorded: 0, has_more: false })),
});
Object.assign(core.rpc.account, { inviteTriage: vi.fn(() => Promise.resolve([])) });

beforeEach(() => {
  goto.mockClear();
  visit('/inbox');
  roomList.rooms = [room];
});

test('switches between notifications, invites and actionable join requests', async () => {
  render(InboxViewHarness);
  const user = userEvent.setup();
  expect(screen.getByRole('main')).toBeInTheDocument();
  expect(screen.getByRole('tab', { name: 'Notifications' })).toHaveAttribute(
    'aria-selected',
    'true'
  );
  await user.click(screen.getByRole('tab', { name: 'Invites' }));
  expect(goto).toHaveBeenLastCalledWith('/inbox?tab=invites', { replace: true, reset: false });

  await user.click(screen.getByRole('tab', { name: 'Requests' }));
  expect(await screen.findByText('Alice')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Approve' })).toBeInTheDocument();
  expect(goto).toHaveBeenLastCalledWith('/inbox?tab=requests', { replace: true, reset: false });
});

test('opens the requests tab directly from its URL', async () => {
  visit('/inbox?tab=requests');
  render(InboxViewHarness);
  expect(screen.getByRole('tab', { name: 'Requests' })).toHaveAttribute('aria-selected', 'true');
  expect(await screen.findByText('Alice')).toBeInTheDocument();
});

test('keeps the notification filter while navigating tabs with the keyboard', async () => {
  visit('/inbox?filter=mentions');
  render(InboxViewHarness);
  const user = userEvent.setup();
  screen.getByRole('tab', { name: 'Notifications' }).focus();
  await user.keyboard('{ArrowRight}');
  expect(screen.getByRole('tab', { name: 'Bookmarks' })).toHaveFocus();
  expect(goto).toHaveBeenLastCalledWith('/inbox?filter=mentions&tab=bookmarks', {
    replace: true,
    reset: false,
  });
});

test('shows the pending invite count on the invites tab', () => {
  roomList.rooms = [
    room,
    { ...room, room_id: '!a:example.org', state: 'invited' },
    { ...room, room_id: '!b:example.org', state: 'invited' },
  ];
  render(InboxViewHarness);
  expect(screen.getByRole('tab', { name: /Invites/ })).toHaveTextContent('2');
});

test('lands on all notifications when only invites are waiting', () => {
  roomList.rooms = [room, { ...room, room_id: '!a:example.org', state: 'invited' }];
  render(InboxViewHarness);
  expect(screen.getByRole('tab', { name: 'Notifications' })).toHaveAttribute(
    'aria-selected',
    'true'
  );
  expect(screen.getByRole('button', { name: /^All$/ })).toHaveAttribute('aria-pressed', 'true');
});

test('lands on the notifications tab with unread rooms and pending invites', () => {
  roomList.rooms = [
    withCounts({ ...room, unread: 1, notifying: 1, highlight: 1 }),
    { ...room, room_id: '!a:example.org', state: 'invited' },
  ];
  render(InboxViewHarness);
  expect(screen.getByRole('tab', { name: 'Notifications' })).toHaveAttribute(
    'aria-selected',
    'true'
  );
});

test('keeps an explicit tab over pending invites', () => {
  visit('/inbox?tab=notifications');
  roomList.rooms = [room, { ...room, room_id: '!a:example.org', state: 'invited' }];
  render(InboxViewHarness);
  expect(screen.getByRole('tab', { name: /Notifications/ })).toHaveAttribute(
    'aria-selected',
    'true'
  );
});

test('an ordinary room badge does not add a row to all notifications', async () => {
  roomList.rooms = [
    withCounts({
      ...room,
      is_direct: true,
      direct_targets: [],
      unread: 2,
      notifying: 2,
      notification: { room: null, default: 'all' },
    }),
  ];
  render(InboxViewHarness);
  expect(await screen.findByText('No unread replies or mentions.')).toBeInTheDocument();
  expect(screen.queryByRole('listitem')).not.toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Mark all as read' })).toBeDisabled();
});

test('shows a background catch-up failure and retries unread rooms from the inbox', async () => {
  const mention = {
    room_id: room.room_id,
    event_id: '$mention',
    ts: 100,
    sender: '@alice:example.org',
    sender_name: 'Alice',
    body: 'A mention recovered after going back online',
    emotes: [],
    kind: 'mention',
    reply_to_event_id: null,
    jump_event_id: '$mention',
    reaction_key: null,
    keyword: null,
    highlight: true,
    is_direct: false,
    encrypted: false,
    read: false,
    thread_root: null,
    reply: false,
  } satisfies InboxItemView;
  roomList.rooms = [withCounts({ ...room, unread: 1, notifying: 1 })];
  core.session = { account_id: 'test-account' };
  Object.assign(core, { status: 'ready' });
  core.subscribeEvents.mockClear();
  const backfill = core.rpc.notifications.backfillInbox;
  backfill.mockClear();
  const offline = Promise.withResolvers<Awaited<ReturnType<typeof backfill>>>();
  backfill.mockReturnValueOnce(offline.promise);
  const inbox = core.rpc.notifications.inbox;
  backfill.mockImplementationOnce(() => {
    inbox.mockResolvedValue({ items: [mention], has_more: false });
    for (const [handler] of core.subscribeEvents.mock.calls) handler({ type: 'inbox_changed' });
    return Promise.resolve({ recorded: 1, has_more: false });
  });
  try {
    const { rerender } = render(InboxViewHarness, { showInbox: false });
    expect(backfill).toHaveBeenCalledWith({ include_read: false, room_id: null });
    await rerender({ showInbox: true });
    expect(screen.getByText('Checking your rooms…')).toBeInTheDocument();
    offline.reject(new Error('offline'));
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not load notifications.');
    expect(screen.queryByText('No unread replies or mentions.')).not.toBeInTheDocument();

    await userEvent.setup().click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByText(mention.body)).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(backfill.mock.calls).toEqual([
      [{ include_read: false, room_id: null }],
      [{ include_read: false, room_id: null }],
    ]);
  } finally {
    core.session = null;
    Object.assign(core, { status: 'signed-out' });
    inbox.mockResolvedValue({ items: [], has_more: false });
  }
});
