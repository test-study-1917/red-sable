import en from '../../src/locales/en.json' with { type: 'json' };
import { expect, test, SIGNED_OUT } from './fixtures/test';

test.use({ storageState: SIGNED_OUT });

test.beforeEach(async ({ installRoomCore }) => {
  await installRoomCore('ready');
});

test('history indexing starts off and sharing stays opt-in', async ({ page }) => {
  await page.goto('/settings/search');
  const sharing = page.getByRole('switch', { name: en.settings.searchSharing, exact: true });
  const crawler = page.getByRole('switch', { name: en.settings.searchCrawler, exact: true });
  await expect(sharing).not.toBeChecked();
  await expect(crawler).not.toBeChecked();

  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.__e2eCalls.findLast((call) => call.method === 'session.set_search_options')?.params
      )
    )
    .toMatchObject({ sharing: false, crawler: false });
  expect(await page.evaluate(() => window.__e2eCommands.includes('search.peer_start'))).toBe(false);

  await sharing.click();
  await expect
    .poll(() => page.evaluate(() => window.__e2eCommands.includes('search.peer_start')))
    .toBe(true);
  const calls = await page.evaluate(() => window.__e2eCalls);
  const enabled = calls.findIndex(
    (call) =>
      call.method === 'session.set_search_options' && (call.params as { sharing: boolean }).sharing
  );
  expect(enabled).toBeGreaterThanOrEqual(0);
  expect(enabled).toBeLessThan(calls.findIndex((call) => call.method === 'search.peer_start'));

  await page.reload();
  await expect(sharing).toBeChecked();
  await expect(page.getByText(en.settings.searchPeerHint)).toBeVisible();

  await sharing.click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.__e2eCalls.findLast((call) => call.method === 'session.set_search_options')?.params
      )
    )
    .toMatchObject({ sharing: false });
});

test('unsupported browsers keep direct sharing unavailable without starting it', async ({
  page,
}) => {
  await page.addInitScript(() => {
    Object.defineProperty(window, 'RTCPeerConnection', { value: undefined });
    localStorage.setItem('sable-preferences', JSON.stringify({ searchSharing: true }));
  });
  await page.goto('/settings/search');
  await expect(page.getByText(en.settings.searchPeerUnsupported)).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(() => {
        const calls = window.__e2eCalls.filter(
          (call) => call.method === 'session.set_search_options'
        );
        return calls.at(-1)?.params;
      })
    )
    .toMatchObject({ sharing: false });
  expect(await page.evaluate(() => window.__e2eCommands.includes('search.peer_start'))).toBe(false);
});
