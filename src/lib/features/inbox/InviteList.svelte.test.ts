// @vitest-environment happy-dom

import { render, screen } from '@testing-library/svelte';
import { userEvent } from '@testing-library/user-event';
import { tick } from 'svelte';
import { afterEach, expect, test, vi } from 'vitest';

import type { RoomListItemView } from '#src/generated/protocol';
import type { CoreClient } from '#lib/core/client.svelte.js';

vi.mock('#lib/core/context.js');

import { core } from '#lib/core/__mocks__/context.js';

const rooms = vi.hoisted(() => [] as RoomListItemView[]);
vi.mock('#lib/rooms/room-list.svelte.js', () => ({
  useRoomList: () => ({ rooms, byId: () => undefined }),
  roomPathParamFromId: (roomId: string) => roomId,
}));

vi.mock('$app/state', () => import('#lib/test-support/app-state.js'));
import { goto } from '#lib/test-support/app-navigation.js';
import { visit } from '#lib/test-support/app-state.js';
vi.mock('$app/navigation', () => import('#lib/test-support/app-navigation.js'));
vi.mock('#lib/rooms/presence.svelte.js', async () => {
  const actual = await vi.importActual<typeof import('#lib/rooms/presence.svelte.js')>(
    '#lib/rooms/presence.svelte.js'
  );
  return { ...actual, usePresenceStore: () => ({ get: () => null }) };
});

import { preferences } from '#lib/settings/preferences.svelte.js';
import { dismissedInvites } from '#lib/rooms/dismissed-invites.svelte.js';

import InviteList from './InviteList.svelte';

const account = {
  dismissedInvites: vi.fn(() => Promise.resolve([])),
  setInviteDismissed: vi.fn(({ room_id, dismissed }: { room_id: string; dismissed: boolean }) =>
    Promise.resolve(dismissed ? [room_id] : [])
  ),
};
Object.assign(core.rpc.account, account);

function invite(roomId: string, name: string): RoomListItemView {
  return {
    room_id: roomId,
    name,
    state: 'invited',
    latest_event: null,
    display_name: name,
  } as unknown as RoomListItemView;
}

afterEach(() => {
  preferences.streamerMode = false;
  dismissedInvites.stop();
  rooms.length = 0;
});

function names(): string[] {
  return [...document.querySelectorAll('.name-text')].map((node) => node.textContent);
}

function triaged(
  entries: [roomId: string, inviter: string, sharesRoom: boolean, banned?: boolean][]
): void {
  Object.assign(core.rpc.account, {
    inviteTriage: vi.fn(() =>
      Promise.resolve(
        entries.map(([room_id, inviter, shares_room, banned = false]) => ({
          room_id,
          inviter,
          reason: null,
          shares_room,
          inviter_banned: banned,
        }))
      )
    ),
  });
}

function groupTitles(): string[] {
  return screen
    .getAllByRole('heading', { level: 3 })
    .map((heading) => heading.textContent.replace(/\s+/g, ' ').trim());
}

test('opening a sidebar invite reveals its group and only highlights that invite', async () => {
  visit('/inbox?tab=invites&room=!b%3Aexample.org');
  rooms.push(invite('!a:example.org', 'Alpha'), invite('!b:example.org', 'Beta'));
  triaged([
    ['!a:example.org', '@friend:example.org', true],
    ['!b:example.org', '@spammer:example.org', false, true],
  ]);
  dismissedInvites.start(core as unknown as CoreClient);
  render(InviteList);

  await vi.waitFor(() => {
    expect(document.querySelector('.card.highlighted')).toHaveAttribute(
      'data-room-id',
      '!b:example.org'
    );
  });
  expect(names()).toEqual(['Alpha', 'Beta']);
  expect(goto).toHaveBeenCalledWith(
    '/inbox?tab=invites',
    expect.objectContaining({ replace: true })
  );
});

test('a hidden invite moves behind the hidden toggle and can be restored', async () => {
  rooms.push(invite('!a:example.org', 'Alpha'), invite('!b:example.org', 'Beta'));
  triaged([
    ['!a:example.org', '@friend:example.org', true],
    ['!b:example.org', '@friend:example.org', true],
  ]);
  dismissedInvites.start(core as unknown as CoreClient);
  render(InviteList);
  await vi.waitFor(() => {
    expect(names()).toEqual(['Alpha', 'Beta']);
  });

  await dismissedInvites.dismiss('!a:example.org');
  await vi.waitFor(() => {
    expect(names()).toEqual(['Beta']);
  });

  await userEvent.click(screen.getByRole('button', { name: /^1 hidden/ }));
  expect(names()).toEqual(['Alpha']);
});

test('invites are grouped by sender and accept all only covers people you know', async () => {
  rooms.push(
    invite('!a:example.org', 'Alpha'),
    invite('!b:example.org', 'Beta'),
    invite('!c:example.org', 'Gamma'),
    invite('!d:example.org', 'Delta')
  );
  triaged([
    ['!a:example.org', '@friend:example.org', true],
    ['!b:example.org', '@friend:example.org', true],
    ['!c:example.org', '@stranger:example.org', false],
    ['!d:example.org', '@spammer:example.org', false, true],
  ]);
  const joinRoom = vi.fn(({ address }: { address: string }) => Promise.resolve(address));
  Object.assign(core.rpc.rooms, { join: joinRoom });
  dismissedInvites.start(core as unknown as CoreClient);
  render(InviteList);
  await vi.waitFor(() => {
    expect(groupTitles()).toEqual(['From people you know 2', 'From strangers 1', 'Likely spam 1']);
  });
  expect(names()).toEqual(['Alpha', 'Beta', 'Gamma']);

  await userEvent.click(screen.getByRole('button', { name: /^Accept all/ }));
  await vi.waitFor(() => {
    expect(joinRoom).toHaveBeenCalledTimes(2);
  });
  expect(joinRoom.mock.calls.map(([params]) => params.address)).toEqual([
    '!a:example.org',
    '!b:example.org',
  ]);
});

test('a stranger DM invite shows the inviter id and both badges', async () => {
  rooms.push({ ...invite('!a:example.org', 'Alpha'), is_direct: true });
  triaged([['!a:example.org', '@stranger:elsewhere.org', false]]);
  dismissedInvites.start(core as unknown as CoreClient);
  render(InviteList);
  await vi.waitFor(() => {
    expect(names()).toEqual(['Alpha']);
  });
  expect(screen.getByText('(@stranger:elsewhere.org)')).toBeTruthy();
  expect(screen.getByText('No rooms in common')).toBeTruthy();
  expect(screen.getByText('Direct message')).toBeTruthy();
});

test('an invite from someone you know has neither badge', async () => {
  rooms.push(invite('!a:example.org', 'Alpha'));
  triaged([['!a:example.org', '@friend:example.org', true]]);
  dismissedInvites.start(core as unknown as CoreClient);
  render(InviteList);
  await vi.waitFor(() => {
    expect(names()).toEqual(['Alpha']);
  });
  expect(screen.queryByText('No rooms in common')).toBeNull();
  expect(screen.queryByText('Direct message')).toBeNull();
});

test('privacy hides invite fallback names while keeping the real IDs for acceptance', async () => {
  const roomId = '!private:example.org';
  const sender = '@stranger:elsewhere.org';
  rooms.push(invite(roomId, roomId));
  triaged([[roomId, sender, true]]);
  const join = vi.fn(({ address }: { address: string }) => Promise.resolve(address));
  Object.assign(core.rpc.rooms, { join });
  Object.assign(core, {
    userProfile: () => Promise.resolve({ user_id: sender, display_name: null }),
  });
  dismissedInvites.start(core as unknown as CoreClient);
  preferences.streamerMode = true;
  const { container } = render(InviteList);
  expect(await screen.findByText('(@••••••••)')).toBeVisible();
  expect(container.textContent).not.toMatch(/stranger|elsewhere.org|private:example/);
  expect(names()).toEqual(['!••••••••']);
  preferences.streamerMode = false;
  await tick();
  expect(screen.getByText('(@stranger:elsewhere.org)')).toBeVisible();
  preferences.streamerMode = true;
  await tick();
  await userEvent.click(screen.getByRole('button', { name: 'Accept' }));
  await vi.waitFor(() => {
    expect(join.mock.calls[0]?.[0].address).toBe(roomId);
  });
});

test('clicking the inviter opens their profile', async () => {
  rooms.push(invite('!a:example.org', 'Alpha'));
  triaged([['!a:example.org', '@stranger:elsewhere.org', false]]);
  const userProfile = vi.fn(() =>
    Promise.resolve({ user_id: '@stranger:elsewhere.org', display_name: 'Stranger' })
  );
  Object.assign(core, { userProfile, userRelations: vi.fn(() => new Promise(() => undefined)) });
  dismissedInvites.start(core as unknown as CoreClient);
  render(InviteList);
  await vi.waitFor(() => {
    expect(names()).toEqual(['Alpha']);
  });
  await userEvent.click(screen.getByRole('button', { name: /@stranger:elsewhere.org/ }));
  expect(userProfile).toHaveBeenCalledWith('@stranger:elsewhere.org');
  expect(await screen.findByText('Stranger')).toBeTruthy();
});
