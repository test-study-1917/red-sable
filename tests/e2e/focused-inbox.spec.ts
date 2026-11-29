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
  await inbox.getByRole('button', { name: 'Show read', exact: true }).click();
  await expect(inbox.getByRole('listitem')).toHaveCount(1);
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
  const bell = page.getByRole('link', { name: 'Inbox, 0 unread replies and 1 unread mentions' });
  await expect(bell).toHaveText('0/1');

  await page.evaluate(() => window.__e2eLeaveRoom('!room:example.test'));

  await expect(inbox.getByRole('listitem')).toHaveCount(0);
  await expect(page.getByRole('link', { name: 'Inbox', exact: true })).toBeVisible();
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
