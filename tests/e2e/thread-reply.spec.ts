import en from '../../src/locales/en.json' with { type: 'json' };
import { expect, test } from './fixtures/test';

test('a thread falls back to its latest message unless the user replies to a specific one', async ({
  app,
  page,
  admin,
  guest,
}) => {
  const roomId = await admin.createRoom({
    name: `Thread replies ${String(Date.now())}`,
    invite: [guest.userId],
  });
  await guest.join(roomId);
  const root = await admin.sendMessage(roomId, 'Original discussion');
  const relation = {
    'm.relates_to': {
      rel_type: 'm.thread',
      event_id: root,
      is_falling_back: true,
      'm.in_reply_to': { event_id: root },
    },
  };
  const earlier = await guest.sendMessage(roomId, 'Earlier message', relation);
  const latest = await admin.sendMessage(roomId, 'Most recent message', relation);
  const posted = async (body: string) =>
    (await admin.recentMessages(roomId)).find((message) => message.body === body);

  await page.setViewportSize({ width: 1400, height: 900 });
  await page.addInitScript(() => {
    localStorage.setItem('sable-preferences', JSON.stringify({ threadPresentation: 'panel' }));
  });
  await app.openRoom(roomId);
  await page.locator('.room-view > .timeline .thread-summary').click();
  const thread = page.getByRole('region', { name: en.timeline.thread, exact: true });
  const editor = thread.locator('[contenteditable="true"]').first();
  const send = thread.getByRole('button', { name: en.timeline.sendMessage, exact: true });
  await expect(thread.locator(`[data-event-id="${latest}"] .message`)).toBeVisible();
  await editor.fill('Continue the thread');
  await send.click();
  await expect(editor).toBeEmpty();
  await expect
    .poll(() => posted('Continue the thread'))
    .toMatchObject({
      'm.relates_to': {
        rel_type: 'm.thread',
        event_id: root,
        is_falling_back: true,
        'm.in_reply_to': { event_id: latest },
      },
    });

  await thread.locator(`[data-event-id="${earlier}"] .message`).click({ button: 'right' });
  await page.getByRole('menuitem', { name: en.timeline.reply, exact: true }).click();
  await editor.fill('Reply to the earlier message');
  await send.click();
  await expect
    .poll(() => posted('Reply to the earlier message'))
    .toMatchObject({
      'm.relates_to': {
        rel_type: 'm.thread',
        event_id: root,
        'm.in_reply_to': { event_id: earlier },
      },
    });
});
