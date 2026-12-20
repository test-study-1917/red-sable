import { afterEach, expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import * as fakeHistory from '#lib/platform/overlay-back-history.test.svelte.js';

vi.mock('./call-telemetry', () => ({ CallTelemetry: vi.fn() }));
vi.mock('$app/navigation', () => ({ goto: fakeHistory.goto }));
vi.mock('$app/state', () => ({ page: fakeHistory.pageStub }));

import { setLanguage } from '#lib/i18n.js';
import type { CallSession } from './call-session.svelte.js';
import { idleTransportState, type CallVideoRect } from './call-transport';
import CallViewHarness from './CallViewHarness.test.svelte';

afterEach(() => vi.restoreAllMocks());

test('both fullscreen controls resize native video', async () => {
  await setLanguage('en');
  await page.viewport(390, 844);
  const request = vi.spyOn(HTMLElement.prototype, 'requestFullscreen');
  vi.spyOn(history, 'go').mockImplementation(fakeHistory.go);
  const place = vi.fn((_rect: CallVideoRect) => Promise.resolve());
  const session = {
    lifecycle: 'active',
    mediaReady: true,
    failure: null,
    deviceError: null,
    startedAt: null,
    layout: { pinned: null, gridForced: false },
    watchedScreenShareIds: ['screen'],
    views: 0,
    deafened: false,
    encryptsMedia: false,
    canScreenShare: false,
    reactions: new Map(),
    customReactions: { list: [], load: async () => {} },
    ownReactionActive: false,
    canSwitchCamera: false,
    remoteVideo: { place, clear: vi.fn(() => Promise.resolve()) },
    rooms: [],
    members: [],
    transport: {
      ...idleTransportState(),
      connection: 'connected',
      self: { identity: 'me', local: true },
      participants: [
        { identity: 'bob', screenShare: { id: 'screen', muted: false, subscribed: true } },
      ],
    },
    roomFor: () => undefined,
    participantControl: () => undefined,
    toggleWatchScreenShare: vi.fn(),
  } as unknown as CallSession;
  const { container, unmount } = await render(CallViewHarness, { session, members: [] });
  container.style.cssText = 'container-type:size;display:flex;width:280px;height:400px';
  const stage = container.querySelector<HTMLElement>('.stage');
  const tile = container.querySelector<HTMLElement>('.tile.screen');
  const slot = tile?.querySelector<HTMLElement>('.video');
  const top = stage?.querySelector<HTMLElement>('.top');
  if (!stage || !tile || !slot || !top) throw new Error('call not rendered');

  const screenFullscreen = page.elementLocator(top).getByRole('button', {
    name: 'Full screen',
    exact: true,
  });
  for (const surface of [stage, tile]) {
    await page.elementLocator(tile).hover();
    await page
      .elementLocator(top)
      .getByRole('button', {
        name: surface === stage ? 'Expand call view' : 'Full screen',
        exact: true,
      })
      .click();
    for (const [width, height] of [
      [390, 844],
      [844, 390],
    ]) {
      await page.viewport(width, height);
      await expect
        .poll(() => surface.getBoundingClientRect())
        .toMatchObject({
          x: 0,
          y: 0,
          width,
          height,
        });
      await expect
        .poll(() => {
          const rect = slot.getBoundingClientRect();
          const last = place.mock.calls.at(-1)?.[0];
          return (
            last && Math.abs(last.width - rect.width) < 1 && Math.abs(last.height - rect.height) < 1
          );
        })
        .toBe(true);
      expect(slot.clientWidth).toBeGreaterThan(0);
      expect(slot.clientHeight).toBeGreaterThan(0);
      expect(document.fullscreenElement).toBeNull();
      expect(tile.querySelector('.video')).toBe(slot);
    }
    await page
      .elementLocator(surface === stage ? top : tile)
      .getByRole('button', { name: surface === stage ? 'Restore call view' : 'Exit full screen' })
      .click();
    await expect.poll(() => container.contains(surface)).toBe(true);
  }
  expect(request).not.toHaveBeenCalled();

  await page.elementLocator(tile).hover();
  await page
    .elementLocator(top)
    .getByRole('button', { name: 'Expand call view', exact: true })
    .click();
  (screenFullscreen.element() as HTMLButtonElement).focus();
  await userEvent.keyboard('{Enter}');
  const exitScreenFullscreen = page
    .elementLocator(tile)
    .getByRole('button', { name: 'Exit full screen' });
  await expect.element(exitScreenFullscreen).toHaveFocus();
  await userEvent.keyboard('{Enter}');
  await expect.element(screenFullscreen).toHaveFocus();
  expect(stage.classList.contains('expanded')).toBe(true);
  expect(stage.contains(tile)).toBe(true);
  await userEvent.keyboard('{Enter}');
  await expect.element(exitScreenFullscreen).toHaveFocus();
  await userEvent.keyboard('{Escape}');
  await expect.element(screenFullscreen).toHaveFocus();
  await userEvent.keyboard('{Enter}');
  await expect.element(exitScreenFullscreen).toHaveFocus();
  await expect.poll(fakeHistory.entries).toBe(3);
  fakeHistory.go(-1);
  await expect.poll(() => stage.contains(tile)).toBe(true);
  await expect.element(screenFullscreen).toHaveFocus();
  await userEvent.keyboard('{Enter}');
  await unmount();
  expect(document.querySelector('.expanded')).toBeNull();
});
