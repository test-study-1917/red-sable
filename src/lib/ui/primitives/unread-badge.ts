import type { UnreadCount } from '#lib/rooms/unread.js';

export type UnreadBadgeMode = 'dot' | 'count';

export type UnreadBadgeCounts = UnreadCount;

export interface UnreadBadgeSettings {
  showUnreadCounts: boolean;
  badgeCountDMsOnly: boolean;
  showPingCounts: boolean;
}

export interface UnreadBadgeView {
  mode: UnreadBadgeMode;
  count: number;
  highlight: boolean;
  partial?: boolean;
}

export function resolveUnreadBadge(
  counts: UnreadBadgeCounts | undefined,
  settings: UnreadBadgeSettings,
  dm = false
): UnreadBadgeView | null {
  if (counts === undefined) return null;

  const mention = counts.highlight > 0;
  const count = mention ? counts.highlight : counts.unread;
  if (count <= 0) {
    return counts.marked ? { mode: 'dot', count: 0, highlight: false } : null;
  }

  const notified = (counts.notifying ?? 0) > 0;
  const highlight = mention || notified;
  const numeric = mention
    ? settings.showPingCounts
    : notified || (dm ? settings.badgeCountDMsOnly : settings.showUnreadCounts);
  if (!numeric) return { mode: 'dot', count, highlight };

  const displayed = notified && !mention ? (counts.notifying ?? count) : count;
  return {
    mode: 'count',
    count: displayed,
    highlight,
    partial: counts.partial && !mention && displayed === counts.unread,
  };
}

export function hideQuietDot(
  badge: UnreadBadgeView | null,
  showUnreadDots: boolean
): UnreadBadgeView | null {
  if (showUnreadDots || badge === null) return badge;
  return badge.mode === 'dot' && !badge.highlight && badge.count > 0 ? null : badge;
}

export function formatUnreadCount(count: number, partial = false): string {
  if (count > 1000) return '1k+';
  const label = count === 1000 ? '1k' : String(count);
  return partial ? `${label}+` : label;
}
