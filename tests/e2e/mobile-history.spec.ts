import type { Page } from '@playwright/test';

import { expect, test, SIGNED_OUT } from './fixtures/test';
import { historyItems, timelineItem } from './fixtures/timeline-items';

test.use({
  storageState: SIGNED_OUT,
  hasTouch: true,
  viewport: { width: 412, height: 915 },
});

const historyLength = (page: Page): Promise<number> => page.evaluate(() => history.length);

async function pickRoom(page: Page, name: RegExp): Promise<void> {
  await page.getByRole('button', { name: /^Back to rooms/ }).click();
  await expect(page.locator('#drawer-toggle')).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('treeitem', { name }).click();
  await expect(page.locator('#drawer-toggle')).toHaveAttribute('aria-pressed', 'false');
}

async function backThroughList(page: Page, roomUrl: string): Promise<void> {
  await page.goBack();
  await expect(page.locator('#drawer-toggle')).toHaveAttribute('aria-pressed', 'true');
  await expect(page).toHaveURL(roomUrl);
  await page.goBack();
  await expect(page).toHaveURL(/\/rooms$/);
}

for (const source of ['reply', 'link']) {
  for (const returnToLive of [false, true]) {
    test(`mobile: back after ${source} jumps${returnToLive ? ' and jump to latest' : ''}`, async ({
      page,
      core,
      timeline,
      installRoomCore,
    }) => {
      await installRoomCore('ready');
      await page.goto('/rooms');
      await page.getByRole('treeitem', { name: /^General/ }).click();
      await expect(page).toHaveURL(/\/rooms\/[^/]+$/);
      await expect(page.locator('#drawer-toggle')).toHaveAttribute('aria-pressed', 'false');
      const roomUrl = page.url();
      await expect(page.locator('.timeline-viewport:not(.initial)')).toBeVisible();
      const subscription = await core.subscription();
      await core.emitTimelineDiff(subscription, [
        {
          op: 'reset',
          values: [
            timelineItem('target-one', 'First target'),
            timelineItem('target-two', 'Second target'),
            ...historyItems({
              idPrefix: 'history',
              label: 'History',
              count: returnToLive ? 40 : 0,
              timestampBase: 1_700_000_000_000,
            }),
            ...['one', 'two'].map((id) => ({
              ...timelineItem(`jump-${id}`, `Jump ${id}`),
              content: {
                kind: 'message' as const,
                body: `Jump ${id}`,
                html: `<a href="https://matrix.to/#/!room:example.test/$target-${id}:example.test">Jump ${id}</a>`,
                msgtype: 'text',
                edited: false,
              },
              in_reply_to: {
                selected_quote: null,
                event_id: `$target-${id}:example.test`,
                sender: '@alice:example.test',
                sender_mentioned: false,
                sender_name: 'Alice',
                body: `Target ${id}`,
                fallback: null,
                emotes: [],
              },
            })),
          ],
        },
      ]);

      for (const id of ['one', 'two']) {
        if (returnToLive) await timeline.scrollToBottomAndNotify();
        const origin = timeline.itemByEventId(`$jump-${id}:example.test`);
        const trigger =
          source === 'link'
            ? origin.getByRole('link', { name: `Jump ${id}`, exact: true })
            : origin.locator('.reply-preview');
        await trigger.click();
        await expect
          .poll(() => new URL(page.url()).searchParams.get('event'))
          .toBe(`$target-${id}:example.test`);
        await expect(timeline.itemByEventId(`$target-${id}:example.test`)).toBeInViewport();
      }

      if (returnToLive) {
        // Keep the reply's origin distinct from the live edge while reading the original.
        await core.emitTimelineDiff(subscription, [
          {
            op: 'append',
            values: historyItems({
              idPrefix: 'newer',
              label: 'Newer',
              count: 60,
              timestampBase: 1_700_000_001_000,
            }),
          },
        ]);
        if (source === 'reply') {
          await page.getByRole('button', { name: 'Back to where you were', exact: true }).click();
          await expect(timeline.itemByEventId('$jump-two:example.test')).toBeInViewport();
          await expect
            .poll(() => new URL(page.url()).searchParams.get('event'))
            .toBe('$jump-two:example.test');
        }
        await page.getByRole('button', { name: 'Jump to latest', exact: true }).click();
        await expect(page).toHaveURL(roomUrl);
        await expect(timeline.itemByEventId('$newer-59:example.test')).toBeInViewport();
        await expect.poll(() => timeline.distanceFromBottom()).toBeLessThanOrEqual(1);
      }

      await backThroughList(page, roomUrl);
    });
  }
}

test('mobile: switching rooms from the list replaces the entry, so back leaves the stack', async ({
  page,
  installRoomCore,
}) => {
  await installRoomCore('ready');
  await page.goto('/rooms');
  await page.getByRole('treeitem', { name: /^General/ }).click();
  await expect(page).toHaveURL(/\/rooms\/[^/]+$/);
  await expect(page.locator('#drawer-toggle')).toHaveAttribute('aria-pressed', 'false');
  const general = page.url();
  const length = await historyLength(page);

  await pickRoom(page, /^Random/);
  const random = page.url();
  expect(random).not.toBe(general);
  await pickRoom(page, /^General/);
  await expect(page).toHaveURL(general);
  await pickRoom(page, /^Random/);
  await expect(page).toHaveURL(random);
  expect(await historyLength(page)).toBe(length);

  await backThroughList(page, random);
});

test('mobile: a settings section pops to the menu, and close returns to the page that opened settings', async ({
  page,
  installRoomCore,
}) => {
  await installRoomCore('ready');
  await page.goto('/rooms');
  await page.getByRole('treeitem', { name: /^General/ }).click();
  await expect(page).toHaveURL(/\/rooms\/[^/]+$/);
  await page.getByRole('button', { name: /^Back to rooms/ }).click();
  await expect(page.locator('#drawer-toggle')).toHaveAttribute('aria-pressed', 'true');
  await page.getByRole('link', { name: 'Manage accounts' }).click();
  await expect(page).toHaveURL(/\/profile$/);
  await page.getByRole('button', { name: 'Settings', exact: true }).click();
  await expect(page).toHaveURL(/\/settings$/);
  await page.getByRole('link', { name: 'Timeline' }).click();
  await expect(page).toHaveURL(/\/settings\/timeline$/);
  const length = await historyLength(page);

  await page.getByRole('button', { name: 'Back', exact: true }).click();
  await expect(page).toHaveURL(/\/settings$/);
  expect(await historyLength(page)).toBe(length);

  await page.getByRole('link', { name: 'Timeline' }).click();
  await page.getByRole('button', { name: 'Back', exact: true }).click();
  await expect(page).toHaveURL(/\/settings$/);

  await page.getByRole('button', { name: 'Close', exact: true }).click();
  await expect(page).toHaveURL(/\/profile$/);
});

test('mobile: tabs share one history entry, and back from any of them returns to the list', async ({
  page,
  installRoomCore,
}) => {
  await installRoomCore('ready');
  await page.goto('/direct');
  const tab = (href: string) => page.locator(`.content-panel .mobile-tools a[href="${href}"]`);
  await page.locator('.navigation-panel .mobile-tools a[href="/inbox"]').click();
  await expect(page).toHaveURL(/\/inbox$/);
  const length = await historyLength(page);

  await tab('/navigate').click();
  await expect(page).toHaveURL(/\/navigate$/);
  await tab('/profile').click();
  await expect(page).toHaveURL(/\/profile$/);
  await tab('/direct').click();
  await expect(page).toHaveURL(/\/direct$/);
  await page.locator('.navigation-panel .mobile-tools a[href="/inbox"]').click();
  await expect(page).toHaveURL(/\/inbox$/);
  expect(await historyLength(page)).toBe(length);

  await page.goBack();
  await expect(page).toHaveURL(/\/direct$/);
});
