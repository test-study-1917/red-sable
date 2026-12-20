import type {} from '@vitest/browser-playwright';
import { RemoteTrackPublication, RemoteVideoTrack, Track, TrackEvent } from 'livekit-client';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { cdp, page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';

import { RoomCallLayoutState } from '../room/room-call-layout.svelte.js';

vi.mock('$app/navigation', () => import('#lib/test-support/app-navigation.js'));
vi.mock('$app/state', () => import('#lib/test-support/app-state.js'));
vi.mock('./call-telemetry', () => ({ CallTelemetry: vi.fn() }));

import { setLanguage } from '#lib/i18n.js';
import type { CoreClient } from '#lib/core/client.svelte.js';
import { CallSession } from './call-session.svelte.js';
import { idleTransportState } from './call-transport';
import CallViewHarness from './CallViewHarness.test.svelte';
import ScreenShareZoom from './ScreenShareZoom.svelte';

beforeEach(() => setLanguage('en'));
afterEach(() => vi.restoreAllMocks());

function activeCall({
  onModerate,
  sharing = false,
  native = true,
  startedAt = null,
}: {
  onModerate?: ReturnType<CallSession['participantControl']>;
  sharing?: boolean;
  native?: boolean;
  startedAt?: number | null;
} = {}): CallSession {
  const overlay = native
    ? { place: vi.fn(() => Promise.resolve()), clear: vi.fn(() => Promise.resolve()) }
    : undefined;
  const track = { id: 'camera', muted: false, subscribed: true };
  const screenShare = sharing ? { ...track, id: 'screen' } : undefined;
  return {
    lifecycle: 'active',
    mediaReady: true,
    failure: null,
    deviceError: null,
    startedAt,
    layout: { pinned: null, gridForced: false },
    watchedScreenShareIds: screenShare ? [screenShare.id] : [],
    views: 0,
    deafened: false,
    microphoneEnabled: true,
    inputMode: 'voice-activity',
    encryptsMedia: false,
    canScreenShare: true,
    reactions: new Map(),
    customReactions: { list: [], load: async () => {} },
    ownReactionActive: false,
    canSwitchCamera: true,
    audioRoutes: { list: () => Promise.resolve([]), select: () => Promise.resolve() },
    localVideo: overlay,
    remoteVideo: overlay,
    rooms: [],
    members: [],
    transport: {
      ...idleTransportState(),
      connection: 'connected',
      microphoneEnabled: true,
      self: {
        identity: 'me',
        local: true,
        camera: sharing ? { ...track, id: 'self-camera' } : undefined,
      },
      participants: [{ identity: 'bob', camera: track, microphone: track, screenShare }],
    },
    roomFor: () => undefined,
    participantControl: () => onModerate,
  } as unknown as CallSession;
}

async function renderCall(session = activeCall(), splitChat = false) {
  const screen = await render(CallViewHarness, {
    session,
    members: [],
    onOpenSettings: vi.fn(),
    splitChat,
  });
  screen.container.style.cssText = 'display:flex;width:402px;height:700px';
  return screen;
}

test('a narrow call opens its reaction sheet and sends without ending the call', async () => {
  await page.viewport(360, 740);
  const session = activeCall({ native: false });
  const send = vi.fn(() => Promise.resolve());
  session.sendReaction = send;
  const screen = await renderCall(session);
  screen.container.style.width = '360px';
  await userEvent.click(screen.getByRole('button', { name: 'Reactions', exact: true }));
  const party = page.getByRole('button', { name: 'React with party' });
  await expect.element(party).toBeVisible();
  await userEvent.click(party);
  expect(send).toHaveBeenCalledWith(expect.objectContaining({ name: 'party', emoji: '🎉' }));
  await expect.element(party).not.toBeInTheDocument();
  expect(session.lifecycle).toBe('active');
});

function playSharedScreen(video: HTMLVideoElement): MediaStream {
  const canvas = document.createElement('canvas');
  canvas.width = 1280;
  canvas.height = 720;
  const stream = canvas.captureStream();
  video.srcObject = stream;
  canvas.getContext('2d')?.fillRect(0, 0, canvas.width, canvas.height);
  return stream;
}

test.for([
  { width: 1600, height: 500, count: 1, columns: 1 },
  { width: 1600, height: 900, count: 2, columns: 2 },
  { width: 400, height: 900, count: 2, columns: 1 },
  { width: 1600, height: 900, count: 9, columns: 3 },
])(
  'lays out $count call tiles at $width×$height in $columns columns',
  async ({ width, height, count, columns }) => {
    const session = activeCall({ native: false });
    session.transport.self = undefined;
    session.transport.participants = Array.from({ length: count }, (_, index) => ({
      identity: `guest-${index}`,
      microphone: { id: `microphone-${index}`, muted: false, subscribed: true },
    }));
    const screen = await renderCall(session);
    screen.container.style.width = `${width}px`;
    screen.container.style.height = `${height}px`;
    const grid = screen.container.querySelector('.grid');
    if (!grid) throw new Error('Call grid not rendered');
    const tiles = [...grid.querySelectorAll('.tile')];
    expect(tiles).toHaveLength(count);
    await expect
      .poll(() => {
        const bounds = tiles.map((tile) => tile.getBoundingClientRect());
        if (bounds.some((box) => box.width === 0)) return 0;
        return bounds.filter((box) => Math.abs(box.top - bounds[0].top) < 1).length;
      })
      .toBe(columns);
    if (count === 1) {
      const { width: tileWidth, height: tileHeight } = tiles[0].getBoundingClientRect();
      expect(tileHeight).toBeCloseTo(grid.getBoundingClientRect().height, 0);
      expect(tileWidth / tileHeight).toBeCloseTo(16 / 9);
    }
  }
);

test('a full reconnect keeps the remote tile in place without stale media', async () => {
  const session = new CallSession({} as CoreClient);
  session.lifecycle = 'active';
  session.mediaReady = true;
  const self = {
    identity: 'me',
    user_id: '@alice:x',
    device_id: 'LAPTOP',
    backend_id: 'publisher',
    member_id: null,
    joined_ts: 0,
    screen_sharing: false,
    deafened: false,
    unverified_device: false,
  };
  session.members = [self, { ...self, identity: 'bob', user_id: '@bob:x' }];
  const connected = activeCall({ native: false }).transport;
  connected.participants[0].backendId = 'publisher';
  session.transport = connected;
  const screen = await renderCall(session);
  const tiles = () => screen.container.querySelectorAll('.grid .tile');
  const remote = tiles()[1];
  expect(remote.querySelector('video')).not.toBeNull();
  session.transport = { ...connected, participants: [] };
  await expect.poll(() => remote.querySelector('video')).toBeNull();
  session.transport = { ...session.transport, connection: 'reconnecting' };
  const status = screen.container.querySelector('.status');
  await expect.poll(() => status?.textContent).toContain('Reconnecting');
  expect(status?.textContent).toContain('1 other person in the call');
  expect(tiles()).toHaveLength(2);
  expect(tiles()[1]).toBe(remote);
  expect(remote.textContent).toContain('@bob:x');
  expect(remote.textContent).toContain('Connection lost');
  session.transport = connected;
  await expect.poll(() => remote.querySelector('video')).not.toBeNull();
  expect(tiles()[1]).toBe(remote);
  session.transport = { ...connected, participants: [] };
  session.members = [self];
  await expect.element(screen.getByText('Waiting for others to join')).toBeVisible();
  expect(tiles()).toHaveLength(1);
});

test('a tap over hidden call controls only wakes them', async () => {
  await page.viewport(430, 800);
  const session = activeCall({ native: false });
  const toggleMicrophone = vi.fn(() => Promise.resolve());
  session.toggleMicrophone = toggleMicrophone;
  const screen = await renderCall(session);
  const stage = screen.getByRole('region', { name: 'Call' }).element();
  const mute = screen.getByRole('button', { name: 'Mute microphone', exact: true });
  const touch = cdp();
  async function tapMute() {
    const box = mute.element().getBoundingClientRect();
    const { left = 0, top = 0 } = window.frameElement?.getBoundingClientRect() ?? {};
    const point = { x: left + box.left + box.width / 2, y: top + box.top + box.height / 2 };
    await touch.send('Input.dispatchTouchEvent', { type: 'touchStart', touchPoints: [point] });
    await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  }
  stage.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }));
  await expect.element(stage).toHaveClass('resting');
  await tapMute();
  await expect.element(stage).not.toHaveClass('resting');
  expect(toggleMicrophone).not.toHaveBeenCalled();
  await tapMute();
  expect(toggleMicrophone).toHaveBeenCalledOnce();
});

test('the wrapped controls dock floats inside the stage without reserving space below the video', async () => {
  await page.viewport(402, 874);
  const screen = await renderCall(activeCall({ native: false }));
  const { container } = screen;
  const stage = container.querySelector<HTMLElement>('.stage');
  const controls = container.querySelector<HTMLElement>('.dock .controls');
  const video = container.querySelector<HTMLElement>('.tile .video');
  if (!stage || !controls || !video) throw new Error('call not rendered');

  await expect.poll(() => video.getBoundingClientRect().height).toBeGreaterThan(0);
  const stageBox = stage.getBoundingClientRect();
  const controlsBox = controls.getBoundingClientRect();
  expect(controlsBox.left).toBeGreaterThanOrEqual(stageBox.left);
  expect(controlsBox.right).toBeLessThanOrEqual(stageBox.right);
  expect(controlsBox.bottom).toBeLessThanOrEqual(stageBox.bottom);
  expect(video.getBoundingClientRect().bottom).toBeGreaterThan(controlsBox.top);
  await expect
    .element(screen.getByRole('button', { name: 'Collapse participant panel' }))
    .not.toBeInTheDocument();
});

test('a native camera view on a phone stays clear of the controls dock', async () => {
  await page.viewport(402, 874);
  const { container } = await renderCall();
  const controls = container.querySelector<HTMLElement>('.dock .controls');
  const video = container.querySelector<HTMLElement>('.tile .video');
  if (!controls || !video) throw new Error('call not rendered');

  await expect.poll(() => video.getBoundingClientRect().height).toBeGreaterThan(0);
  await expect
    .poll(() => controls.getBoundingClientRect().top - video.getBoundingClientRect().bottom)
    .toBeGreaterThanOrEqual(0);
});

test.for([
  { width: 980, axis: 'clientWidth' },
  { width: 402, axis: 'clientHeight' },
] as const)(
  'collapsing the participant panel frees up $axis without interrupting screen share',
  async ({ width, axis }, { onTestFinished }) => {
    await page.viewport(width + 32, 800);
    const screen = await renderCall(activeCall({ sharing: true, native: false }));
    screen.container.style.width = `${width}px`;
    const focus = screen.container.querySelector<HTMLElement>('.focus');
    const viewport = screen.container.querySelector<HTMLElement>('.screen-share-viewport');
    const video = viewport?.querySelector('video');
    if (!focus || !viewport || !video) throw new Error('Shared screen not rendered');

    const stream = playSharedScreen(video);
    onTestFinished(() => {
      for (const track of stream.getTracks()) track.stop();
    });
    await expect.poll(() => video.videoWidth).toBe(1280);
    const strip = screen.getByRole('list', { name: '2 participants' });
    const collapse = screen.getByRole('button', { name: 'Collapse participant panel' });
    const expand = screen.getByRole('button', { name: 'Expand participant panel' });
    await expect.element(strip).toBeVisible();
    await expect.element(collapse).toHaveAttribute('aria-expanded', 'true');
    const expandedSize = viewport[axis];
    const gap = Number.parseFloat(getComputedStyle(focus).gap);
    const panelSize = (strip.element() as HTMLElement)[axis];
    const clearance = Number.parseFloat(getComputedStyle(focus).paddingBlockEnd);
    if (axis === 'clientHeight') {
      const dock = screen.container.querySelector('.dock');
      if (!dock) throw new Error('Call dock not rendered');
      expect(strip.element().getBoundingClientRect().bottom).toBeLessThanOrEqual(
        dock.getBoundingClientRect().top
      );
    }

    await userEvent.click(collapse);
    await expect.element(expand).toHaveAttribute('aria-expanded', 'false');
    await expect.element(strip).not.toBeInTheDocument();
    await expect.poll(() => viewport[axis]).toBe(expandedSize + panelSize + gap + clearance);
    expect(screen.container.querySelector('.featured video')).toBe(video);
    expect(video.srcObject).toBe(stream);
    expect(new DOMMatrixReadOnly(getComputedStyle(video).transform).isIdentity).toBe(true);

    await userEvent.click(expand);
    await expect.element(strip).toBeVisible();
    await expect.poll(() => viewport[axis]).toBe(expandedSize);
    expect(screen.container.querySelector('.featured video')).toBe(video);
  }
);

test.for([false, true])(
  'focused screen controls stay over the timed share and hide without resizing it (split chat: %s)',
  async (splitChat) => {
    await page.viewport(splitChat ? 1150 : 1280, 900);
    const session = activeCall({
      sharing: true,
      native: false,
      startedAt: Date.now() - 3_600_000,
    });
    if (!splitChat) {
      session.encryptsMedia = true;
      session.transport.participants[0].screenShareAudio = {
        id: 'audio',
        muted: false,
        subscribed: true,
      };
    }
    const screen = await renderCall(session, splitChat);
    screen.container.style.width = splitChat ? '1150px' : '980px';
    if (splitChat) screen.container.style.height = '500px';
    const stage = screen.getByRole('region', { name: 'Call' }).element();
    if (splitChat) {
      await expect
        .poll(() => stage.closest('.room-call-layout')?.getAttribute('data-call-layout'))
        .toBe('side-by-side');
      expect(stage.getBoundingClientRect().width).toBeCloseTo((1150 - 8) * 0.6, 0);
    }
    const viewport = stage.querySelector('.screen-share-viewport');
    const top = stage.querySelector('.top');
    const center = top?.querySelector('.top-center');
    const stop = top?.querySelector('.stop-watching button');
    if (!viewport || !top || !center || !stop) throw new Error('Focused share not rendered');
    const shareActions = [...top.querySelectorAll('.actions button')];
    expect(shareActions).toHaveLength(splitChat ? 3 : 4);
    expect(center.textContent).toMatch(/1:00:\d{2}/);
    await userEvent.hover(page.elementLocator(viewport));
    for (const panel of ['Collapse participant panel', 'Expand participant panel']) {
      await expect
        .poll(() =>
          Math.abs(top.getBoundingClientRect().right - viewport.getBoundingClientRect().right)
        )
        .toBeLessThan(1);
      const row = center.getBoundingClientRect();
      const videoBox = viewport.getBoundingClientRect();
      if (panel === 'Collapse participant panel') {
        const strip = stage.querySelector('.strip:not([hidden])');
        if (!strip) throw new Error('Participant strip not rendered');
        expect(strip.getBoundingClientRect().left).toBeGreaterThan(videoBox.right);
      }
      const wraps = splitChat && panel === 'Collapse participant panel';
      if (!wraps) {
        expect(row.left + row.width / 2).toBeCloseTo(videoBox.left + videoBox.width / 2, 0);
      }
      expect(stop.getBoundingClientRect().right).toBeLessThan(row.left);
      const targets = [stop, ...shareActions].map((button) => {
        const box = button.getBoundingClientRect();
        const x = box.x + box.width / 2;
        const y = box.y + box.height / 2;
        expect(box.left).toBeGreaterThan(videoBox.left);
        expect(box.right).toBeLessThan(videoBox.right);
        expect(box.top).toBeGreaterThanOrEqual(videoBox.top);
        expect(box.bottom).toBeLessThan(videoBox.bottom);
        if (wraps && button !== stop) {
          expect(box.top).toBeGreaterThanOrEqual(row.bottom);
        }
        if (!wraps || button === stop) expect(y).toBeCloseTo(row.y + row.height / 2, 0);
        return () => button.contains(document.elementFromPoint(x, y));
      });
      const bounds = {
        x: videoBox.x,
        y: videoBox.y,
        width: videoBox.width,
        height: videoBox.height,
      };
      stage.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }));
      await expect.poll(() => getComputedStyle(top).opacity).toBe('0');
      expect(viewport.getBoundingClientRect()).toMatchObject(bounds);
      for (const hit of targets) expect(hit()).toBe(false);
      await userEvent.hover(page.elementLocator(viewport));
      await expect.poll(() => getComputedStyle(top).opacity).toBe('1');
      for (const hit of targets) expect(hit()).toBe(true);
      await userEvent.click(screen.getByRole('button', { name: 'Screen share zoom', exact: true }));
      await expect
        .element(screen.getByRole('slider', { name: 'Screen share zoom level' }))
        .toBeVisible();
      await userEvent.click(screen.getByRole('button', { name: 'Screen share zoom', exact: true }));
      expect(viewport.getBoundingClientRect()).toMatchObject(bounds);
      await userEvent.click(screen.getByRole('button', { name: panel }));
    }
  }
);

test('web screen tools return to the tile in standalone fullscreen', async () => {
  const screen = await renderCall(activeCall({ sharing: true, native: false }));
  const tile = screen.container.querySelector('.featured .tile.screen');
  const top = screen.container.querySelector('.top');
  if (!tile || !top) throw new Error('Focused share not rendered');
  const fullscreen = page
    .elementLocator(top)
    .getByRole('button', { name: 'Full screen', exact: true });
  (fullscreen.element() as HTMLButtonElement).focus();
  await userEvent.keyboard('{Enter}');
  await expect.poll(() => document.fullscreenElement).toBe(tile);
  const tileControls = page.elementLocator(tile);
  await expect
    .element(tileControls.getByRole('button', { name: 'Stop watching bob’s screen' }))
    .toBeVisible();
  await expect
    .element(tileControls.getByRole('button', { name: 'Exit full screen' }))
    .toHaveFocus();
  await userEvent.keyboard('{Enter}');
  await expect.poll(() => document.fullscreenElement).toBeNull();
  await expect.element(fullscreen).toHaveFocus();
});

test('a short stage keeps the focused video tall with participants expanded', async () => {
  const screen = await renderCall(activeCall({ sharing: true, native: false }));
  screen.container.style.height = '240px';
  const viewport = screen.container.querySelector('.screen-share-viewport');
  const top = screen.container.querySelector('.top');
  const topCenter = top?.querySelector('.top-center');
  const strip = screen.container.querySelector('.strip');
  if (!viewport || !top || !topCenter || !strip) throw new Error('Focused share not rendered');
  await userEvent.hover(page.elementLocator(viewport));
  expect(viewport.clientHeight).toBeGreaterThan(200);
  expect(strip.getBoundingClientRect().top).toBeGreaterThanOrEqual(
    top.getBoundingClientRect().bottom
  );
  const topBox = topCenter.getBoundingClientRect();
  const emptyTopSpace = document.elementFromPoint(topBox.left + 4, topBox.top + topBox.height / 2);
  expect(viewport.contains(emptyTopSpace)).toBe(true);
  const end = screen.container.querySelector('.dock .action button');
  if (!end) throw new Error('Hang up not rendered');
  const box = end.getBoundingClientRect();
  expect(
    end.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
  ).toBe(true);
  await userEvent.click(screen.getByRole('button', { name: 'Screen share zoom', exact: true }));
  await expect
    .element(screen.getByRole('slider', { name: 'Screen share zoom level' }))
    .toBeVisible();
});

test.for([
  [402, 240],
  [320, 340],
])(
  'a %ipx short stage keeps screen actions reachable beside a pinned camera',
  async ([width, height]) => {
    const session = activeCall({ sharing: true, native: false });
    session.layout = { pinned: 'me:camera', gridForced: false };
    const screen = await renderCall(session);
    screen.container.style.width = `${width}px`;
    screen.container.style.height = `${height}px`;
    const tile = screen.container.querySelector('.strip .tile.screen');
    if (!tile) throw new Error('Screen not rendered in the participant strip');
    const zoom = screen.getByRole('button', { name: 'Screen share zoom', exact: true });
    await userEvent.hover(page.elementLocator(tile));
    await userEvent.click(zoom);
    await expect.element(zoom).toHaveAttribute('aria-expanded', 'true');
    await userEvent.click(zoom);
    const strip = tile.parentElement;
    if (!strip) throw new Error('Missing participant strip');
    expect(getComputedStyle(strip).paddingInlineEnd).toBe('0px');
    for (const button of tile.querySelectorAll('.actions button, .stop-watching button')) {
      button.scrollIntoView({ block: 'nearest' });
      const box = button.getBoundingClientRect();
      expect(
        button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
      ).toBe(true);
    }
  }
);

test('a watched screen in a short nine-tile grid keeps its controls inside the tile', async () => {
  const session = activeCall({ sharing: true, native: false });
  for (let index = 0; index < 6; index++) {
    session.transport.participants.push({
      identity: `guest-${index}`,
      camera: { id: `camera-${index}`, muted: false, subscribed: true },
    });
  }
  session.layout = { pinned: null, gridForced: true };
  const screen = await renderCall(session);
  screen.container.style.height = '240px';
  const tile = screen.container.querySelector('.grid .tile.screen');
  if (!tile) throw new Error('Grid screen tile not rendered');
  expect(screen.container.querySelectorAll('.grid > .tile')).toHaveLength(9);
  const zoom = screen.getByRole('button', { name: 'Screen share zoom', exact: true });
  await userEvent.hover(page.elementLocator(tile));
  await userEvent.click(zoom);
  await expect.element(zoom).toHaveAttribute('aria-expanded', 'true');
  for (const button of tile.querySelectorAll('.actions button, .stop-watching button')) {
    const box = button.getBoundingClientRect();
    expect(
      button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
    ).toBe(true);
  }
});

test('a short native stage keeps the watched share controls reachable beside a pinned camera', async ({
  onTestFinished,
}) => {
  await cdp().send('Emulation.setTouchEmulationEnabled', { enabled: true });
  onTestFinished(async () => {
    await cdp().send('Emulation.setTouchEmulationEnabled', { enabled: false });
  });
  await page.viewport(320, 340);
  const session = activeCall({ sharing: true });
  if (!session.remoteVideo) throw new Error('Missing native overlay');
  const place = vi.spyOn(session.remoteVideo, 'place');
  const clear = vi.spyOn(session.remoteVideo, 'clear');
  session.layout = { pinned: 'me:camera', gridForced: false };
  session.transport.participants[0].screenShareAudio = {
    id: 'audio',
    muted: false,
    subscribed: true,
  };
  const screen = await renderCall(session);
  screen.container.style.cssText = 'display:flex;width:320px;height:340px';
  const tile = screen.container.querySelector('.strip .screen.overlaid');
  if (!tile) throw new Error('Missing native screen tile');
  tile.scrollIntoView({ block: 'nearest', inline: 'center', behavior: 'instant' });
  const buttons = tile.querySelectorAll('.native-tools button');
  expect(buttons).toHaveLength(4);
  const slot = tile.querySelector('.video');
  if (!slot) throw new Error('Missing native slot');
  const video = slot.getBoundingClientRect();
  expect(video.height).toBeGreaterThan(0);
  for (const button of buttons) {
    button.scrollIntoView({ block: 'nearest', inline: 'nearest', behavior: 'instant' });
    const box = button.getBoundingClientRect();
    expect(box.bottom).toBeLessThanOrEqual(video.top + 1);
    expect(
      button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
    ).toBe(true);
  }
  const volume = tile.querySelector('button[data-volume-toggle]');
  if (!volume) throw new Error('Missing native screen volume control');
  const placement = () =>
    place.mock.calls.filter(([rect]) => rect.trackId === 'screen').at(-1)?.[0];
  const expected = {
    x: video.x,
    y: video.y,
    width: video.width,
    height: video.height,
  };
  await expect.poll(placement).toMatchObject(expected);
  clear.mockClear();
  await userEvent.click(page.elementLocator(volume));
  await expect.element(page.getByRole('slider', { name: 'Volume of bob’s screen' })).toBeVisible();
  expect(slot.getBoundingClientRect().toJSON()).toEqual(video.toJSON());
  await expect.poll(() => clear.mock.calls.some(([id]) => id === 'screen')).toBe(true);
  place.mockClear();
  await userEvent.keyboard('{Escape}');
  await expect.poll(placement).toMatchObject(expected);
});

test('native screen video keeps its slot when the controls hide', async () => {
  await page.viewport(980, 800);
  const session = activeCall({ sharing: true });
  session.transport.participants[0].speaking = true;
  const screen = await renderCall(session);
  const stage = screen.getByRole('region', { name: 'Call' }).element();
  const slot = stage.querySelector('.featured .video');
  const top = stage.querySelector('.top');
  const stop = top?.querySelector('.stop-watching button');
  const enter = top?.querySelector('.actions button[aria-label="Full screen"]');
  if (!slot || !top || !stop || !enter) throw new Error('Native share not rendered');
  await userEvent.click(screen.getByRole('button', { name: 'Collapse participant panel' }));
  const speakers = screen.getByRole('list', { name: 'Speaking now' });
  await expect.element(speakers.getByText('bob', { exact: true })).toBeVisible();
  expect(speakers.element().getBoundingClientRect().top).toBeGreaterThanOrEqual(
    slot.getBoundingClientRect().bottom
  );
  await userEvent.hover(page.elementLocator(slot));
  const bounds = slot.getBoundingClientRect();
  const center = () =>
    document.elementFromPoint(bounds.x + bounds.width / 2, bounds.y + bounds.height / 2);
  const buttonTargets = [stop, enter].map((button) => {
    const box = button.getBoundingClientRect();
    return () =>
      button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
  });
  expect(center()).toBe(slot);
  for (const hit of buttonTargets) expect(hit()).toBe(true);
  stage.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }));
  await expect.poll(() => getComputedStyle(top).opacity).toBe('0');
  for (const hit of buttonTargets) expect(hit()).toBe(false);
  expect(slot.getBoundingClientRect().toJSON()).toEqual(bounds.toJSON());
  expect(center()).toBe(slot);
  await userEvent.hover(page.elementLocator(slot));
  await expect.poll(() => getComputedStyle(top).opacity).toBe('1');
  for (const hit of buttonTargets) expect(hit()).toBe(true);
});

test('the participant menu and removal confirmation keep the toolbar and its anchor in place', async () => {
  await page.viewport(1200, 800);
  const onModerate = vi.fn();
  const session = activeCall({ native: false, sharing: true, onModerate });
  session.transport.participants[0].microphone = undefined;
  const { container } = await render(CallViewHarness, {
    session,
    members: [],
    roomLayout: new RoomCallLayoutState(),
  });
  container.style.cssText = 'display:flex;width:554px;height:600px';
  const stage = page.getByRole('region', { name: 'Call' });
  const stageElement = stage.element();
  const trigger = page.getByRole('button', { name: 'Call controls for bob' });
  await userEvent.hover(stage.getByRole('listitem').filter({ has: trigger }));
  await userEvent.click(trigger);
  const anchor = trigger.element().getBoundingClientRect();
  const leave = vi.fn();
  stageElement.addEventListener('pointerleave', leave);
  const mute = page.getByRole('menuitem', { name: 'Turn off bob’s microphone' });
  await userEvent.hover(mute);
  expect(leave).toHaveBeenCalled();
  await expect.element(stage).not.toHaveClass('resting');
  expect(trigger.element().getBoundingClientRect().toJSON()).toEqual(anchor.toJSON());

  await userEvent.click(page.getByRole('menuitem', { name: 'Remove bob from call' }));
  const dialog = page.getByRole('dialog', { name: 'Remove bob from this call?' });
  await expect.element(dialog).toBeVisible();
  stageElement.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }));
  await expect.element(stageElement).not.toHaveClass('resting');
  await userEvent.click(dialog.getByRole('button', { name: 'Cancel' }));
  expect(onModerate).not.toHaveBeenCalled();
  await expect.element(dialog).not.toBeInTheDocument();
  stageElement.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse' }));
  await expect.element(stage).toHaveClass('resting');
});

test('a pinch keeps its anchor and requests a larger screen from LiveKit', async ({
  onTestFinished,
}) => {
  await page.viewport(1430, 590);
  const peer = new RTCPeerConnection();
  onTestFinished(() => {
    peer.close();
  });
  const { receiver } = peer.addTransceiver('video', { direction: 'recvonly' });
  const track = new RemoteVideoTrack(receiver.track, 'screen', receiver, { pixelDensity: 1 });
  const publication = new RemoteTrackPublication(
    Track.Kind.Video,
    {
      sid: 'screen',
      name: 'screen',
      source: Track.sourceToProto(Track.Source.ScreenShare),
      width: 1280,
      height: 720,
    } as ConstructorParameters<typeof RemoteTrackPublication>[1],
    true
  );
  publication.setTrack(track);
  let requested: Track.Dimensions | undefined;
  publication.on(TrackEvent.UpdateSettings, (settings) => {
    requested = settings;
  });
  const screen = await render(ScreenShareZoom, {
    controlsOpen: false,
    attachVideo: (video: HTMLVideoElement) => {
      track.attach(video);
      return () => {
        track.detach(video);
      };
    },
  });
  screen.container.style.cssText = 'position:relative;width:426px;height:292px';
  const video = screen.container.querySelector('video');
  if (!video) throw new Error('Shared screen not rendered');
  await expect.poll(() => requested).toMatchObject({ disabled: false, width: 426, height: 292 });
  const box = video.getBoundingClientRect();
  const point = { clientX: box.left + 300, clientY: box.top + 100, bubbles: true };
  video.dispatchEvent(new MouseEvent('gesturestart', point));
  video.dispatchEvent(Object.assign(new MouseEvent('gesturechange', point), { scale: 8 }));

  await expect.poll(() => requested).toMatchObject({ disabled: false, width: 3408, height: 2336 });
  const enlarged = video.getBoundingClientRect();
  expect(enlarged.left + 300 * 8).toBe(point.clientX);
  expect(enlarged.top + 100 * 8).toBe(point.clientY);

  video.dispatchEvent(Object.assign(new MouseEvent('gesturechange', point), { scale: 1 }));
  await expect.poll(() => requested).toMatchObject({ disabled: false, width: 426, height: 292 });
  expect(video.getBoundingClientRect().toJSON()).toEqual(box.toJSON());
});

test('zooms and pans the shared screen beside chat and keeps the zoom on resize', async ({
  onTestFinished,
}) => {
  await page.viewport(1280, 900);
  const screen = await renderCall(activeCall({ sharing: true, native: false }), true);
  screen.container.style.width = '1200px';
  const layout = screen.container.querySelector('.room-call-layout');
  const viewport = screen.container.querySelector<HTMLElement>('.screen-share-viewport');
  const video = viewport?.querySelector('video');
  if (!layout || !viewport || !video) throw new Error('Shared screen not rendered');
  await expect
    .element(page.elementLocator(layout))
    .toHaveAttribute('data-call-layout', 'side-by-side');

  const stream = playSharedScreen(video);
  onTestFinished(() => {
    for (const track of stream.getTracks()) track.stop();
  });
  await expect.poll(() => video.videoWidth).toBe(1280);

  const surface = page.elementLocator(viewport);
  const width = viewport.clientWidth;
  const height = viewport.clientHeight;
  await userEvent.hover(surface, { position: { x: width / 2, y: height / 3 } });
  const toggle = screen.getByRole('button', { name: 'Screen share zoom', exact: true });
  await userEvent.click(toggle);
  const slider = screen.getByRole('slider', { name: 'Screen share zoom level' });
  await expect.element(slider).toHaveAttribute('aria-valuenow', '100');
  const sliderTrack = slider.element().closest<HTMLElement>('.slider');
  if (!sliderTrack) throw new Error('Zoom slider not rendered');
  await userEvent.dragAndDrop(slider, page.elementLocator(sliderTrack), {
    targetPosition: { x: sliderTrack.clientWidth / 2, y: sliderTrack.clientHeight / 2 },
  });
  const transform = () => new DOMMatrixReadOnly(getComputedStyle(video).transform);
  const zoomLevel = () =>
    video.getBoundingClientRect().width / viewport.getBoundingClientRect().width;
  await expect.poll(zoomLevel).toBeGreaterThan(1);
  expect(getComputedStyle(viewport).cursor).toBe('grab');

  await userEvent.click(slider);
  const sliderZoom = zoomLevel();
  await userEvent.tab({ shift: true });
  await expect.element(screen.getByRole('group', { name: 'Pan shared screen' })).toHaveFocus();
  await userEvent.keyboard('{ArrowLeft}{ArrowUp}');
  await expect.poll(() => transform().e).toBeGreaterThan(0);
  expect(transform().f).toBeGreaterThan(0);
  expect(zoomLevel()).toBeCloseTo(sliderZoom);
  await userEvent.keyboard('{ArrowRight}{ArrowDown}');
  await expect.poll(() => transform().e).toBe(0);
  expect(transform().f).toBe(0);
  await userEvent.tab();
  await expect.element(slider).toHaveFocus();
  await userEvent.keyboard('{ArrowRight}');
  await expect.poll(zoomLevel).toBeGreaterThan(sliderZoom);

  const initialZoom = zoomLevel();
  const box = viewport.getBoundingClientRect();
  const pinch = new WheelEvent('wheel', {
    ctrlKey: true,
    deltaY: -15,
    clientX: box.left + width * 0.6,
    clientY: box.top + height / 2,
    bubbles: true,
    cancelable: true,
  });
  viewport.dispatchEvent(pinch);
  expect(pinch.defaultPrevented).toBe(true);
  await expect.poll(zoomLevel).toBeGreaterThan(initialZoom);
  expect(transform().e).toBeLessThan(0);
  const beforeDrag = transform().e;
  await userEvent.dragAndDrop(surface, surface, {
    sourcePosition: { x: width / 2, y: height / 2 },
    targetPosition: { x: width / 2 + 70, y: height / 2 },
  });
  await expect.poll(() => transform().e).toBeGreaterThan(beforeDrag);

  const zoom = zoomLevel();
  await userEvent.click(screen.getByRole('slider', { name: 'Resize call' }));
  await userEvent.keyboard('{Shift>}{ArrowLeft}{/Shift}');
  await expect.poll(() => viewport.clientWidth).toBeLessThan(width);
  expect(zoomLevel()).toBeCloseTo(zoom);

  await userEvent.hover(surface);
  await userEvent.click(screen.getByRole('button', { name: 'Place chat below call' }));
  await expect.element(page.elementLocator(layout)).toHaveAttribute('data-call-layout', 'stacked');
  expect(zoomLevel()).toBeCloseTo(zoom);
  await userEvent.click(screen.getByRole('button', { name: 'Place chat beside call' }));
  await expect
    .element(page.elementLocator(layout))
    .toHaveAttribute('data-call-layout', 'side-by-side');
  expect(zoomLevel()).toBeCloseTo(zoom);

  expect(screen.container.querySelector('.featured video')).toBe(video);
  expect(video.srcObject).toBe(stream);
  const chat = screen.getByRole('textbox', { name: 'Chat message' });
  expect(slider.element().getBoundingClientRect().right).toBeLessThan(
    chat.element().getBoundingClientRect().left
  );
  await userEvent.fill(chat, 'Chat stays usable while the screen is zoomed');
  await expect.element(chat).toHaveValue('Chat stays usable while the screen is zoomed');

  const wheel = new WheelEvent('wheel', { deltaY: -2000, bubbles: true, cancelable: true });
  viewport.dispatchEvent(wheel);
  expect(wheel.defaultPrevented).toBe(true);
  await expect.poll(zoomLevel).toBeCloseTo(8);
  expect(video.clientWidth).toBe(Math.round(viewport.getBoundingClientRect().width * 8));
  expect(video.clientHeight).toBe(Math.round(viewport.getBoundingClientRect().height * 8));
  await expect.element(slider).toHaveAttribute('aria-valuenow', '800');
  viewport.dispatchEvent(new WheelEvent('wheel', { deltaY: 250, cancelable: true }));
  await expect.poll(zoomLevel).toBeCloseTo(6);

  await userEvent.hover(surface);
  await userEvent.click(slider);
  await userEvent.keyboard('{Home}');
  await expect.poll(() => transform().isIdentity).toBe(true);
  expect(video.clientWidth).toBe(viewport.clientWidth);
  expect(video.clientHeight).toBe(viewport.clientHeight);
});

test.for([false, true])(
  'native shares fit without a clipped scrolling surface (grid: %s)',
  async (gridForced) => {
    const session = activeCall({ sharing: true });
    session.layout = { pinned: null, gridForced };
    for (const id of ['second', 'third']) {
      session.transport.participants.push({
        identity: id,
        screenShare: { id, muted: false, subscribed: true },
      });
      session.watchedScreenShareIds.push(id);
    }
    if (!session.remoteVideo) throw new Error('Missing native overlay');
    const place = vi.spyOn(session.remoteVideo, 'place');
    const screen = await renderCall(session);
    screen.container.style.height = '500px';
    const list = screen.container.querySelector(gridForced ? '.grid' : '.featured.several');
    if (!list) throw new Error('Missing native share layout');
    await expect
      .poll(() =>
        session.watchedScreenShareIds.every((id) => {
          const rect = place.mock.calls.filter(([rect]) => rect.trackId === id).at(-1)?.[0];
          const bounds = list.getBoundingClientRect();
          return (
            rect &&
            rect.width > 0 &&
            rect.height > 0 &&
            rect.x >= bounds.left - 1 &&
            rect.y >= bounds.top - 1 &&
            rect.x + rect.width <= bounds.right + 1 &&
            rect.y + rect.height <= bounds.bottom + 1
          );
        })
      )
      .toBe(true);
    list.scrollTop = 50;
    expect(list.scrollTop).toBe(0);
  }
);

test('three featured shares keep their actions reachable in a short stage', async () => {
  const session = activeCall({ sharing: true, native: false });
  const audio = { id: 'audio', muted: false, subscribed: true };
  session.transport.participants[0].screenShareAudio = audio;
  for (const id of ['second', 'third']) {
    session.transport.participants.push({
      identity: id,
      screenShare: { ...audio, id },
      screenShareAudio: audio,
    });
  }
  session.watchedScreenShareIds = ['screen', 'second', 'third'];
  const screen = await renderCall(session);
  screen.container.style.width = '320px';
  screen.container.style.height = '240px';
  const buttons = screen.container.querySelectorAll('.featured.several .actions button');
  expect(buttons).toHaveLength(12);
  for (const button of buttons) {
    button.scrollIntoView({ block: 'nearest' });
    const box = button.getBoundingClientRect();
    expect(
      button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
    ).toBe(true);
  }
});

test('a narrow focused share keeps Stop watching reachable with zoom open', async () => {
  const screen = await renderCall(activeCall({ sharing: true, native: false }));
  screen.container.style.width = '320px';
  screen.container.style.height = '340px';
  const tile = screen.container.querySelector('.featured .tile.screen');
  if (!tile) throw new Error('No focused screen');
  await userEvent.hover(page.elementLocator(tile));
  await userEvent.click(screen.getByRole('button', { name: 'Screen share zoom', exact: true }));
  const stop = screen.container.querySelector('.top .stop-watching button');
  if (!stop) throw new Error('Missing Stop watching');
  const box = stop.getBoundingClientRect();
  expect(
    stop.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
  ).toBe(true);
});

test.for([
  { position: 'strip', axis: 'row', width: 320, height: 640 },
  { position: 'strip', axis: 'column', width: 320, height: 340 },
  { position: 'strip', axis: 'column', width: 640, height: 360 },
  { position: 'featured', axis: 'row', width: 320, height: 240 },
] as const)(
  'touch targets remain reachable in the $position at $width×$height',
  async ({ position, axis, width, height }, { onTestFinished }) => {
    await cdp().send('Emulation.setTouchEmulationEnabled', { enabled: true });
    onTestFinished(async () => {
      await cdp().send('Emulation.setTouchEmulationEnabled', { enabled: false });
    });
    expect(matchMedia('(pointer: coarse)').matches).toBe(true);
    const session = activeCall({ sharing: true, native: false });
    session.transport.participants[0].screenShareAudio = {
      id: 'audio',
      muted: false,
      subscribed: true,
    };
    if (position === 'strip') session.layout = { pinned: 'me:camera', gridForced: false };
    const screen = await renderCall(session);
    screen.container.style.width = `${width}px`;
    screen.container.style.height = `${height}px`;
    if (position === 'strip') {
      const strip = screen.container.querySelector('.strip');
      if (!strip) throw new Error('Missing participant strip');
      await expect.poll(() => getComputedStyle(strip).flexDirection).toBe(axis);
    }
    const tile = screen.container.querySelector(`.${position} .screen`);
    if (!tile) throw new Error('Missing audio-sharing tile');
    tile.scrollIntoView({ inline: 'center', block: 'nearest', behavior: 'instant' });
    const tools = position === 'featured' ? screen.container.querySelector('.top') : tile;
    if (!tools) throw new Error('Missing share controls');
    const buttons = tools.querySelectorAll('.actions button');
    expect(buttons).toHaveLength(4);
    for (const button of buttons) {
      button.scrollIntoView({ block: 'nearest' });
      const box = button.getBoundingClientRect();
      expect(box.width).toBeGreaterThanOrEqual(48);
      expect(
        button.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
      ).toBe(true);
    }
    const zoom = screen.getByRole('button', { name: 'Screen share zoom', exact: true });
    await userEvent.click(zoom);
    const slider = screen.getByRole('slider', { name: 'Screen share zoom level' }).element();
    const box = slider.getBoundingClientRect();
    expect(
      slider.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2))
    ).toBe(true);
    await userEvent.click(zoom);
    await expect.element(zoom).toHaveAttribute('aria-expanded', 'false');
    const volume = tools.querySelector('button[data-volume-toggle]');
    if (!volume) throw new Error('Missing volume button');
    await userEvent.click(page.elementLocator(volume));
    const track = tile.querySelector<HTMLElement>('.volume .slider');
    const thumb = tile.querySelector('.volume [role="slider"]');
    if (!track || !thumb) throw new Error('Missing volume slider');
    expect(track.clientWidth).toBeGreaterThan(32);
    const sliderTrack = page.elementLocator(track);
    await userEvent.click(sliderTrack, { position: { x: 8, y: track.clientHeight / 2 } });
    const low = Number(thumb.getAttribute('aria-valuenow'));
    await userEvent.click(sliderTrack, {
      position: { x: track.clientWidth - 8, y: track.clientHeight / 2 },
    });
    expect(Number(thumb.getAttribute('aria-valuenow'))).toBeGreaterThan(low);
    await userEvent.click(page.elementLocator(volume));
    await expect.element(page.elementLocator(volume)).toHaveAttribute('aria-expanded', 'false');
  }
);
