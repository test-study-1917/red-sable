import { expect, test } from 'vitest';

import { roomMentionAudience } from './room-mention';

const levels = { notifications_room: 50 };
const members = Array.from({ length: 50 }, () => ({ membership: 'join' as const }));

test('exactly 50 joined members do not qualify, even with invites and former members', () => {
  expect(
    roomMentionAudience(levels, 50, [...members, { membership: 'invite' }, { membership: 'leave' }])
  ).toBeNull();
});

test('the 51st joined member triggers confirmation for an eligible sender', () => {
  const largeRoom = [...members, { membership: 'join' as const }];
  expect(roomMentionAudience(levels, 50, largeRoom)).toBe(51);
  expect(roomMentionAudience(levels, 49, largeRoom)).toBeNull();
  expect(roomMentionAudience(null, 100, largeRoom)).toBeNull();
  expect(roomMentionAudience(levels, undefined, largeRoom)).toBeNull();
});
