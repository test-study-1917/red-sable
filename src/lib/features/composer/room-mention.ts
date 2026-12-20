import type { MemberView, RoomPowerLevelsView } from '#src/generated/protocol';

const ROOM_MENTION_CONFIRM_MEMBERS = 50;

/** How many people an `@room` would notify, or `null` when it asks for no confirmation. */
export function roomMentionAudience(
  levels: Pick<RoomPowerLevelsView, 'notifications_room'> | null,
  ownPowerLevel: number | undefined,
  members: readonly Pick<MemberView, 'membership'>[]
): number | null {
  if (levels === null || ownPowerLevel === undefined || ownPowerLevel < levels.notifications_room)
    return null;
  let joined = 0;
  for (const member of members) {
    if (member.membership === 'join') joined += 1;
  }
  return joined > ROOM_MENTION_CONFIRM_MEMBERS ? joined : null;
}
