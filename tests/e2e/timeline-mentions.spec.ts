import { expect, test, SIGNED_OUT } from './fixtures/test';
import { quietFor, RECEIPT_COALESCE_MS } from './fixtures/settle';
import { timelineItem } from './fixtures/timeline-items';

declare global {
  interface Window {
    __e2eWindowFocused: boolean;
  }
}

test.use({ storageState: SIGNED_OUT });

test('a mention that arrived in the background is seen once the window is focused again', async ({
  page,
  app,
  timeline,
  core,
  installRoomCore,
}) => {
  await page.addInitScript(() => {
    window.__e2eWindowFocused = true;
    document.hasFocus = () => window.__e2eWindowFocused;
  });
  await installRoomCore('ready');
  await app.openRoom('!room:example.test');
  await timeline.expectRevealed();
  const control = page.getByRole('button', { name: /^Next unread mention/ });
  await expect(control).toBeHidden();

  await page.evaluate(() => {
    window.__e2eWindowFocused = false;
    window.dispatchEvent(new Event('blur'));
  });
  await core.emitTimelineDiff(await core.subscription(), [
    { op: 'push_back', value: { ...timelineItem('pinged', 'A ping for you'), mention: 'loud' } },
  ]);
  await page.evaluate(() => {
    window.__e2eMentionEventIds = ['$pinged:example.test'];
    window.__e2eEmitTimelineEvent({ type: 'inbox_changed' });
  });
  await expect(timeline.message('A ping for you')).toBeInViewport();
  await expect(control).toBeVisible();
  const row = timeline.message('A ping for you').locator('xpath=ancestor-or-self::article[1]');
  const tint = await row.evaluate((element) => {
    const sample = document.createElement('span');
    sample.style.backgroundColor = 'color-mix(in srgb, var(--warn-container) 25%, transparent)';
    element.append(sample);
    const color = getComputedStyle(sample).backgroundColor;
    sample.remove();
    return color;
  });
  await expect(row).toHaveCSS('background-color', tint);

  await page.evaluate(() => {
    window.__e2eWindowFocused = true;
    window.dispatchEvent(new Event('focus'));
  });
  await expect(control).toBeHidden();
  await expect(row).toHaveClass(/mention-loud/);
  await expect(row).toHaveCSS('background-color', tint);
});

test('a mention listed only after the window is focused again is seen too', async ({
  page,
  app,
  timeline,
  core,
  installRoomCore,
}) => {
  await page.addInitScript(() => {
    window.__e2eWindowFocused = true;
    document.hasFocus = () => window.__e2eWindowFocused;
  });
  await installRoomCore('ready');
  await app.openRoom('!room:example.test');
  await timeline.expectRevealed();
  const control = page.getByRole('button', { name: /^Next unread mention/ });
  await expect(control).toBeHidden();

  await page.evaluate(() => {
    window.__e2eWindowFocused = false;
    window.dispatchEvent(new Event('blur'));
  });
  await core.emitTimelineDiff(await core.subscription(), [
    { op: 'push_back', value: { ...timelineItem('pinged', 'A ping for you'), mention: 'loud' } },
  ]);
  await expect(timeline.message('A ping for you')).toBeInViewport();
  await page.evaluate(() => {
    window.__e2eWindowFocused = true;
    window.dispatchEvent(new Event('focus'));
  });
  await timeline.waitForScrollSettled();

  const listed = await page.evaluate(
    () => window.__e2eCalls.filter((call) => call.method === 'notifications.inbox').length
  );
  await page.evaluate(() => {
    window.__e2eMentionEventIds = ['$pinged:example.test'];
    window.__e2eEmitTimelineEvent({ type: 'inbox_changed' });
  });
  await expect
    .poll(() =>
      page.evaluate(
        () => window.__e2eCalls.filter((call) => call.method === 'notifications.inbox').length
      )
    )
    .toBeGreaterThan(listed);
  // Long enough for the answer to reach the room, so a control that shows late is caught.
  await quietFor(page, RECEIPT_COALESCE_MS);
  await expect(control).toBeHidden();
});

test('an already-read reply to me keeps its row highlight without a mention', async ({
  app,
  timeline,
  core,
  installRoomCore,
  page,
}) => {
  await installRoomCore('ready');
  await app.openRoom('!room:example.test');
  await timeline.expectRevealed();
  const original = {
    ...timelineItem('mine', 'Original question'),
    is_own: true,
    sender: '@e2e:example.test',
  };
  const reply = {
    ...timelineItem('answer', 'Already read answer'),
    in_reply_to: {
      event_id: '$mine:example.test',
      sender: null,
      sender_name: null,
      sender_mentioned: false,
      selected_quote: null,
      body: null,
      emotes: [],
      fallback: null,
    },
  };
  await core.emitTimelineDiff(await core.subscription(), [
    { op: 'push_back', value: original },
    { op: 'push_back', value: reply },
  ]);
  const row = timeline.message('Already read answer').locator('xpath=ancestor-or-self::article[1]');
  await expect(row).toHaveClass(/mention-silent/);
  await expect(row.locator('.reply-body')).toHaveText('Original question');
  await expect(page.getByRole('button', { name: /^Next unread mention/ })).toBeHidden();
});
