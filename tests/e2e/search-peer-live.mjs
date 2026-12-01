import assert from 'node:assert/strict';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { chromium, webkit } from '@playwright/test';
import { createServer } from 'vite';

const pending = new Map();
const pages = [];
const browsers = [];
let sequence = 0;
let stopping = false;
let stage = 'starting the browsers';
const input = createInterface({ input: process.stdin });
input.on('line', (line) => {
  const message = JSON.parse(line);
  if ('event' in message) {
    if (stopping) return;
    void pages[message.side].evaluate((event) => window.peerEvent(event), message.event);
  } else {
    const request = pending.get(message.id);
    pending.delete(message.id);
    if ('error' in message) request.reject(new Error(message.error));
    else request.resolve(message.ok);
  }
});

function call(side, method, params = {}) {
  const id = sequence++;
  return new Promise((resolve, reject) => {
    pending.set(id, { resolve, reject });
    process.stdout.write(`${JSON.stringify({ id, side, method, params })}\n`);
  });
}

const options = {
  disk_budget_mb: 100,
  crawler: false,
  sharing: true,
  unmetered_only: true,
  server_search: false,
  foreground: true,
  tuning: {
    crawl_pause_ms: 3000,
    trickle_pause_ms: 10000,
    flush_interval_secs: 60,
    batch: 50,
    base_events: 20000,
    max_events: 50000,
  },
};

const server = await createServer({
  configFile: false,
  root: fileURLToPath(new URL('../..', import.meta.url)),
  appType: 'custom',
  logLevel: 'error',
  optimizeDeps: { noDiscovery: true, include: [] },
  resolve: {
    alias: {
      '#src': fileURLToPath(new URL('../../src', import.meta.url)),
      '#lib': fileURLToPath(new URL('../../src/lib', import.meta.url)),
    },
  },
  server: { host: '127.0.0.1', port: 0, ws: false },
});
server.middlewares.use((request, response, next) => {
  if (request.url !== '/') return next();
  response.setHeader('Content-Type', 'text/html');
  response.end('<!doctype html><title>Peer test</title>');
});
const timeout = setTimeout(() => {
  console.error(`Search transfer timed out while ${stage}`);
  process.exit(1);
}, 60_000);
try {
  await server.listen();
  const { port } = server.httpServer.address();
  for (const [side, engine] of [chromium, webkit].entries()) {
    stage = `starting ${engine.name()}`;
    const browser = await engine.launch({
      headless: true,
      ...(engine === chromium && { args: ['--disable-features=WebRtcHideLocalIpsWithMdns'] }),
    });
    browsers.push(browser);
    const page = await browser.newPage();
    pages.push(page);
    await page.goto(`http://127.0.0.1:${port}/`);
    await page.exposeFunction('peerCall', (method, params) => call(side, method, params));
    await page.exposeFunction('peerData', (sessionId, frame) =>
      call(side, 'rtc_data', { session_id: sessionId, frame })
    );
    await call(side, 'session.set_search_options', options);
    await page.evaluate(async (side) => {
      const { loadModel } = await import('/src/lib/model/model.ts');
      await loadModel();
      const { watchSearchPeers } = await import('/src/lib/search/search-peer.ts');
      window.largestPeerFrame = 0;
      const send = RTCDataChannel.prototype.send;
      RTCDataChannel.prototype.send = function (data) {
        window.largestPeerFrame = Math.max(
          window.largestPeerFrame,
          typeof data === 'string' ? new TextEncoder().encode(data).length : data.byteLength
        );
        return send.call(this, data);
      };
      const listeners = new Set();
      window.peerEvent = (event) => listeners.forEach((listener) => listener(event));
      const route = (method) => (params) => window.peerCall(method, params);
      const rpc = {
        search: { peerStart: async () => {} },
        rtc: { signal: route('rtc.signal'), close: route('rtc.close') },
        calls: { turnServer: route('calls.turn_server') },
      };
      const listening = Promise.withResolvers();
      window.stopPeers = watchSearchPeers(
        {
          session: { account_id: `device-${side}` },
          rpc,
          rtcData: async (sessionId, frame) =>
            new Uint8Array(await window.peerData(sessionId, Array.from(frame))),
          subscribeEvents(listener) {
            listeners.add(listener);
            listening.resolve();
            return () => listeners.delete(listener);
          },
        },
        { stunServers: [] }
      );
      await listening.promise;
    }, side);
  }
  stage = 'finding the source device';
  await call(0, 'search.peer_start');
  await call(1, 'search.peer_find');
  for (;;) {
    const { sharing } = await call(1, 'search.metrics');
    stage = `finding the source device (${sharing.state}, ${sharing.asked} asked)`;
    if (sharing.state === 'choosing') {
      assert.equal(sharing.candidates.length, 1);
      await call(1, 'search.peer_copy', { device_id: sharing.candidates[0].device_id });
      break;
    }
    if (sharing.state === 'idle' && sharing.outcome !== null) {
      assert.fail(`Device discovery ended with ${sharing.outcome}`);
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  stage = 'receiving the selected device history';
  for (;;) {
    const [source, target] = await Promise.all([0, 1].map((side) => call(side, 'search.metrics')));
    stage = `receiving the selected device history (${source.sharing.state}, ${target.sharing.state})`;
    if (target.sharing.state === 'idle' && target.sharing.outcome !== null) {
      assert.equal(target.sharing.outcome, 'completed');
      if (source.sharing.state === 'idle') {
        assert.equal(target.sharing.transferred_rooms, 1);
        break;
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  const result = await call(1, 'search.messages', { query: 'needle', limit: 100, offset: 0 });
  assert.equal(result.hits.length, 60);
  assert.equal(
    Math.max(
      ...(await Promise.all(pages.map((page) => page.evaluate(() => window.largestPeerFrame))))
    ),
    16 * 1024
  );
} finally {
  stopping = true;
  clearTimeout(timeout);
  await Promise.all(pages.map((page) => page.evaluate(() => window.stopPeers?.()).catch(() => {})));
  await Promise.all(
    pages.map((_, side) =>
      call(side, 'session.set_search_options', { ...options, foreground: false })
    )
  );
  await Promise.all(browsers.map((browser) => browser.close()));
  await server.close();
  while (pending.size > 0) await new Promise((resolve) => setTimeout(resolve, 10));
  input.close();
}
