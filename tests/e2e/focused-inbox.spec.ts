import { expect, test, SIGNED_OUT } from './fixtures/test';
import { COLD_BOOT_TIMEOUT } from './pages/AppShell';
import { timelineItem } from './fixtures/timeline-items';

test.use({ storageState: SIGNED_OUT });

test('a notification stays in Show read after Mark all as read', async ({
  page,
  installRoomCore,
}) => {
  await installRoomCore('ready');
  await page.goto('/inbox');
  const inbox = page.getByRole('main');
  await expect(inbox.getByRole('button', { name: 'All 1', exact: true })).toBeVisible({
    timeout: COLD_BOOT_TIMEOUT,
  });
  await expect(inbox.getByRole('listitem')).toHaveCount(1);
  await inbox.getByRole('button', { name: 'Mark all as read', exact: true }).click();
  await expect(inbox.getByRole('listitem')).toHaveCount(0);
  await expect(inbox.getByRole('button', { name: 'Mark all as read', exact: true })).toBeDisabled();
  const showRead = inbox.getByRole('button', { name: 'Show read', exact: true });
  const originalBackground = await showRead.evaluate(
    (button) => getComputedStyle(button).backgroundColor
  );
  await showRead.click();
  await page.mouse.move(0, 0);
  await expect(showRead).toHaveAttribute('aria-pressed', 'true');
  await expect(showRead).not.toHaveCSS('background-color', originalBackground);
  const groupByRoom = inbox.getByRole('button', { name: 'Group by room' });
  const selectedBackground = await showRead.evaluate(
    (button) => getComputedStyle(button).backgroundColor
  );
  await groupByRoom.click();
  await page.mouse.move(0, 0);
  await expect(groupByRoom).toHaveAttribute('aria-pressed', 'true');
  await expect(groupByRoom).toHaveCSS('background-color', selectedBackground);
  await groupByRoom.click();
  await page.mouse.move(0, 0);
  await expect(groupByRoom).toHaveAttribute('aria-pressed', 'false');
  await expect(groupByRoom).toHaveCSS('background-color', originalBackground);
  await expect(inbox.getByRole('listitem')).toHaveCount(1);
  await showRead.click();
  await page.mouse.move(0, 0);
  await expect(showRead).toHaveAttribute('aria-pressed', 'false');
  await expect(showRead).toHaveCSS('background-color', originalBackground);
  await expect(inbox.getByRole('listitem')).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      window.__e2eCalls
        .filter(
          (call) =>
            call.method === 'notifications.mark_all_notifications_seen' ||
            call.method === 'timeline.mark_read'
        )
        .map((call) => call.method)
    )
  ).toEqual(['notifications.mark_all_notifications_seen']);
});

test('leaving a room removes its notifications from the list and the bell count', async ({
  page,
  installRoomCore,
}) => {
  await installRoomCore('ready');
  await page.goto('/inbox');
  const inbox = page.getByRole('main');
  await expect(inbox.getByRole('listitem')).toHaveCount(1, { timeout: COLD_BOOT_TIMEOUT });
  const bell = page.getByRole('link', { name: 'Inbox, 1 unread notification', exact: true });
  await expect(bell).toHaveText('1');

  await page.evaluate(() => {
    window.__e2eLeaveRoom('!room:example.test');
  });

  await expect(inbox.getByRole('listitem')).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Inbox', exact: true })).toBeVisible();
});

test('the bell shows a single notification across three categories without a second DM dot', async ({
  page,
  installRoomCore,
}) => {
  await page.addInitScript(() => {
    window.__e2eInboxCounts = {
      all: 1,
      total: 1,
      replies: 1,
      mentions: 1,
      threads: 1,
      direct: true,
      room_messages: false,
      room_events: false,
    };
  });
  await installRoomCore('ready');
  await page.goto('/inbox');
  const bell = page.getByRole('link', { name: 'Inbox, 1 unread notification and unread DMs' });
  await expect(bell).toHaveText('1', { timeout: COLD_BOOT_TIMEOUT });
  await expect(bell.locator('.unread-badge-count')).toBeVisible();
  await expect(bell.locator('.inbox-dot, .unread-badge-dot')).toHaveCount(0);
  const badge = await bell.locator('.unread-badge-count').boundingBox();
  const icon = await bell.locator('svg').boundingBox();
  if (!badge || !icon) throw new Error('Bell and count must be visible');
  expect(badge.x).toBeLessThan(icon.x);
  expect(badge.y).toBeLessThan(icon.y);
});

test('the bell has no badge for unread DMs alone', async ({ page, installRoomCore }) => {
  await page.addInitScript(() => {
    window.__e2eInboxCounts = {
      all: 0,
      total: 0,
      replies: 0,
      mentions: 0,
      threads: 0,
      direct: true,
      room_messages: false,
      room_events: false,
    };
  });
  await installRoomCore('ready');
  await page.goto('/inbox');
  const bell = page.getByRole('link', { name: 'Inbox, unread DMs', exact: true });
  await expect(bell).toBeVisible({ timeout: COLD_BOOT_TIMEOUT });
  await expect(bell.locator('.inbox-dot, .unread-badge')).toHaveCount(0);
  await expect(bell).toHaveText('');
});

test('room event descriptions follow the preference and unread rooms are checked before opening the inbox', async ({
  page,
  installRoomCore,
}) => {
  await page.addInitScript(() => {
    window.__e2eInboxCounts = {
      all: 1,
      total: 1,
      mentions: 1,
      replies: 0,
      threads: 0,
      direct: false,
      room_messages: false,
      room_events: true,
    };
  });
  await installRoomCore('unread');
  await page.goto('/rooms');
  await expect
    .poll(
      () =>
        page.evaluate(() =>
          window.__e2eCalls.some(
            (call) =>
              call.method === 'notifications.backfill_inbox' &&
              (call.params as { room_id: string | null }).room_id === null
          )
        ),
      { timeout: COLD_BOOT_TIMEOUT }
    )
    .toBe(true);
  const bell = page.getByRole('link', { name: 'Inbox, 1 unread notification', exact: true });
  await expect(bell).toBeVisible();
  await expect(bell.locator('.inbox-dot')).toHaveCount(0);
  await page.evaluate(() => {
    const saved = JSON.parse(localStorage.getItem('sable-preferences') ?? '{}') as object;
    localStorage.setItem('sable-preferences', JSON.stringify({ ...saved, inboxRoomEvents: true }));
  });
  await page.reload();
  await expect(
    page
      .getByRole('link', { name: 'Inbox, 1 unread notification and other unread activity' })
      .locator('.unread-badge-count')
  ).toHaveText('1');
});

test('Back leaves the inbox even after changing tabs', async ({ page, installRoomCore }) => {
  await installRoomCore('ready');
  await page.goto('/rooms');
  await page.getByRole('link', { name: /^Inbox/ }).click();
  await page.getByRole('tab', { name: 'Bookmarks' }).click();
  await expect(page).toHaveURL(/inbox\?tab=bookmarks/);
  await page.getByRole('main').getByRole('button', { name: 'Back', exact: true }).click();
  await expect(page).toHaveURL(/\/rooms$/);
});

test('a reply shows the original message when its embedded preview has no body', async ({
  page,
  installRoomCore,
}) => {
  await page.addInitScript(
    (reply) => {
      window.__e2eInboxPreview = reply;
    },
    {
      ...timelineItem('general-19', 'Answer to your question'),
      in_reply_to: {
        event_id: '$general-18:example.test',
        sender: '@e2e:example.test',
        sender_name: 'Me',
        sender_mentioned: false,
        selected_quote: null,
        body: null,
        emotes: [],
        fallback: null,
      },
    }
  );
  await installRoomCore('ready');
  await page.goto('/inbox?filter=replies');
  const notification = page.getByRole('main').getByRole('listitem');
  await expect(notification.getByText('Answer to your question')).toBeVisible();
  await expect(notification.locator('.reply-body')).toHaveText('General message 18');
});

test('bookmarks open in the inbox and the standalone page has a way back', async ({
  page,
  installRoomCore,
}) => {
  await page.addInitScript(() => {
    if (sessionStorage.getItem('e2e-bookmarks') !== null) return;
    sessionStorage.setItem(
      'e2e-bookmarks',
      JSON.stringify([
        {
          bookmark_id: 'saved',
          room_id: '!room:example.test',
          room_name: 'General',
          event_id: '$general-18:example.test',
          sender: '@alice:example.test',
          body_preview: 'General message 18',
          event_ts: 1700000000018,
          bookmarked_ts: 1700000000020,
        },
      ])
    );
  });
  await installRoomCore('ready');
  await page.goto('/inbox?filter=mentions');
  await page.getByRole('tab', { name: 'Bookmarks' }).click();
  const saved = page.getByRole('region', { name: 'Bookmarks' }).getByRole('listitem');
  await expect(saved.getByText('General message 18', { exact: true })).toBeVisible();
  await expect(saved.getByRole('button', { name: /Remove bookmark/ })).toBeVisible();
  await page.getByRole('tab', { name: 'Notifications' }).click();
  await expect(page.getByRole('button', { name: /^Mentions/ })).toHaveAttribute(
    'aria-pressed',
    'true'
  );
  await page.goto('/bookmarks');
  await expect(saved.getByText('General message 18', { exact: true })).toBeVisible();
  await page.getByRole('main').getByRole('link', { name: 'Inbox' }).click();
  await expect(page.getByRole('tab', { name: 'Notifications' })).toHaveAttribute(
    'aria-selected',
    'true'
  );
});

test('a long mention wraps, shows the match with context, and scrolls on its own', async ({
  page,
  installRoomCore,
}) => {
  await page.setViewportSize({ width: 390, height: 760 });
  const body = [
    ...Array.from({ length: 15 }, () => 'Earlier context'),
    'Context before @room and after the mention.',
    'nobreak'.repeat(80),
    ...Array.from({ length: 16 }, () => 'Later context'),
  ].join('\n');
  await page.addInitScript(
    (preview) => {
      if (preview.content.kind === 'message') {
        preview.content.html = preview.content.body.replaceAll('\n', '<br>');
      }
      window.__e2eInboxPreview = preview;
    },
    timelineItem('general-19', body)
  );
  await installRoomCore('ready');
  await page.goto('/inbox');
  const preview = page
    .getByRole('region', { name: 'Message preview' })
    .filter({ hasText: 'Context before' });
  await expect(preview.locator('mark')).toHaveText('@room', { timeout: COLD_BOOT_TIMEOUT });
  await expect(preview.locator('mark')).toBeInViewport();
  expect(await preview.evaluate((node) => node.scrollWidth)).toBe(
    await preview.evaluate((node) => node.clientWidth)
  );
  const before = await preview.evaluate((node) => node.scrollTop);
  expect(before).toBeGreaterThan(0);
  await preview.hover();
  await page.mouse.wheel(0, 100);
  await expect.poll(() => preview.evaluate((node) => node.scrollTop)).toBeGreaterThan(before);
});
