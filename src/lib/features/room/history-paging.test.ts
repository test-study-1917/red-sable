// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { afterEach, expect, test, vi } from 'vitest';
import { CoreError } from '#src/transport';
import { HistoryPacer } from './history-paging.js';
import {
  HistoryExportCache,
  createHistoryHtml,
  createHistoryText,
  createHistoryMarkdown,
  filterHistory,
  historyFileParts,
  type ExportedMessage,
} from './room-history-export.js';
import LocalHistoryResults from './LocalHistoryResults.svelte';
import RoomHistoryExportTools from './RoomHistoryExportTools.svelte';
import {
  HISTORY_EXPORT_CONTEXT,
  type RoomHistoryExportContext,
} from './room-history-export-context.js';
import { timelineItem } from './timeline/test-items.js';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

test.each([1, 2, 5, 10] as const)(
  'paces starts at %i pages/s, including time spent reading',
  async (rate) => {
    vi.useFakeTimers();
    const pacer = new HistoryPacer();
    const { signal } = new AbortController();
    const request = vi.fn(() => Promise.resolve('page'));
    await pacer.read(rate, signal, request, vi.fn());
    await vi.advanceTimersByTimeAsync(40);
    const next = pacer.read(rate, signal, request, vi.fn());
    await vi.advanceTimersByTimeAsync(1000 / rate - 41);
    expect(request).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(await next).toBe('page');
    expect(request).toHaveBeenCalledTimes(2);
  }
);

test('a cancelled wait makes no RPC and retains the server cooldown for the next query', async () => {
  vi.useFakeTimers();
  const pacer = new HistoryPacer();
  const controller = new AbortController();
  const request = vi
    .fn(() => Promise.resolve(42))
    .mockRejectedValueOnce(new CoreError({ code: 'rate_limited', retry_after_ms: 2450 }));
  const notify = vi.fn();
  const result = pacer.read(0, controller.signal, request, notify);
  await vi.advanceTimersByTimeAsync(0);
  expect(notify).toHaveBeenCalledWith(2450);
  controller.abort();
  expect(await result).toBeNull();
  const resumed = pacer.read(0, new AbortController().signal, request, notify);
  await vi.advanceTimersByTimeAsync(2449);
  expect(request).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(await resumed).toBe(42);
});

test('429 retries twice at 1s and 2s and propagates the third failure', async () => {
  vi.useFakeTimers();
  const failure = { report: { http: { status: 429 } } };
  const request = vi.fn().mockRejectedValue(failure);
  const notify = vi.fn();
  const check = expect(
    new HistoryPacer().read(0, new AbortController().signal, request, notify)
  ).rejects.toBe(failure);
  await vi.advanceTimersByTimeAsync(3000);
  await check;
  expect(notify.mock.calls).toEqual([[1000], [2000]]);
  expect(request).toHaveBeenCalledTimes(3);
});

test.each([{ code: 'denied' }, { code: 'rate_limited', retry_after_ms: 90000 }])(
  'no immediate retries for %j',
  async (failure) => {
    const request = vi.fn().mockRejectedValue(failure);
    await expect(
      new HistoryPacer().read(0, new AbortController().signal, request, vi.fn())
    ).rejects.toBe(failure);
    expect(request).toHaveBeenCalledTimes(1);
  }
);

test('staged pages preserve equal timestamps, edits, tombstones and fresh search keys', () => {
  const cache = new HistoryExportCache();
  const names = new Map<string, string>();
  const filter = { query: 'old', category: 'all', senderId: '', after: '', before: '' } as const;
  const older = timelineItem('a', 'Old');
  const b = timelineItem('b', 'old');
  const initial = cache.collect([b, older], names);
  expect(filterHistory(initial, filter)).toHaveLength(2);
  cache.stage([b, timelineItem('c', 'New')], names);
  cache.stage(
    [timelineItem('a', 'edited'), { event_id: '$b', content: { kind: 'redacted' } }],
    names
  );
  cache.stage([b], names);
  const final = cache.publish();
  expect(final.map((item) => item.eventId)).toEqual(['$a', '$c']);
  expect(filterHistory(final, filter)).toHaveLength(0);
  expect(filterHistory(final, { ...filter, query: 'EDITED' })).toHaveLength(1);
  expect(cache.publish()).toBe(final);
  expect(initial[0].body).toBe('Old');
});

const entries: ExportedMessage[] = Array.from({ length: 1025 }, (_, i) => ({
  eventId: '$' + i,
  timestamp: 1760000000000 + i,
  senderId: '@a:invalid',
  senderName: '<Alice>',
  body: '``` <>& 中文 ' + i,
  category: i % 2 ? 'file' : 'message',
  hasLink: true,
  links: ['https://example.invalid/'],
}));

test.each([
  ['txt', createHistoryText],
  ['md', createHistoryMarkdown],
  ['html', createHistoryHtml],
] as const)('chunked %s matches the original serializer exactly', async (format, encode) => {
  vi.spyOn(Date, 'now').mockReturnValue(1760000000000);
  const data = await historyFileParts(
    format,
    'room',
    '!room:invalid',
    entries,
    'partial',
    () => true
  );
  expect(await new Blob(data ?? []).text()).toBe(
    encode('room', '!room:invalid', entries, 'partial')
  );
});

test('invalidated export never returns a partial file', async () => {
  let count = 0;
  expect(
    await historyFileParts('html', 'r', '!r:invalid', entries, 'partial', () => ++count < 2)
  ).toBeNull();
});

const empty = { cursor: null, items: [], has_undecryptable_events: false };
async function open(
  readPage: RoomHistoryExportContext['readPage'],
  readCache: RoomHistoryExportContext['readCache'] = () => Promise.resolve(empty)
) {
  const source: RoomHistoryExportContext = {
    roomId: () => '!r:invalid',
    roomName: () => 'room',
    members: () => [],
    timelineItems: () => [],
    reachesLatest: () => true,
    reachesStart: () => true,
    clearCache: () => Promise.resolve(null),
    jumpToMessage: vi.fn(),
    readCache,
    readAttachments: () => Promise.resolve({ items: [] }),
    readPage,
  };
  render(RoomHistoryExportTools, { context: new Map([[HISTORY_EXPORT_CONTEXT, source]]) });
  await fireEvent.click(screen.getByRole('button', { name: '查看及导出聊天记录' }));
}

const cursor = { from: 'one', stop_at: null, through: 123 };
test('speed selector applies to remote reads, stop preserves a partial export and cancels the timer', async () => {
  const read = vi.fn(() => Promise.resolve({ ...empty, cursor, items: [timelineItem('first')] }));
  await open(read);
  const speed = screen.getByLabelText('服务器补读速率');
  expect(speed).toHaveValue('0');
  await fireEvent.change(speed, { target: { value: '1' } });
  await fireEvent.click(screen.getByRole('button', { name: '读取全部历史' }));
  expect(await screen.findByText('first')).toBeVisible();
  expect(speed).toBeDisabled();
  await fireEvent.click(screen.getByRole('button', { name: '停止读取' }));
  expect(screen.getByText(/仅导出已读取结果/)).toBeEnabled();
  expect(speed).toBeEnabled();
  expect(read).toHaveBeenCalledTimes(1);
});

test('cache cycle triggers uncached fallback; remote cycles never look complete', async () => {
  const read = vi.fn(() => Promise.resolve({ ...empty, cursor, items: [timelineItem('remote')] }));
  const cache = vi.fn(() =>
    Promise.resolve({
      ...empty,
      cursor: { timestamp: 1, event_id: '$a' },
      items: [timelineItem('cache')],
    })
  );
  await open(read, cache);
  await fireEvent.click(screen.getByRole('button', { name: '读取全部历史' }));
  await waitFor(() => {
    expect(screen.getByText(/仅导出已读取结果/)).toBeEnabled();
  });
  expect(read).toHaveBeenCalledTimes(2);
  expect(read).toHaveBeenCalledWith(expect.objectContaining({ use_cache: false, cursor: null }));
  expect(screen.queryByText('cache')).toBeNull();
  expect(screen.getByText('remote')).toBeVisible();
});

test('late page after stop is ignored, unreadable flag and removals survive a partial result', async () => {
  const deferred =
    Promise.withResolvers<Awaited<ReturnType<RoomHistoryExportContext['readPage']>>>();
  const read = vi
    .fn<RoomHistoryExportContext['readPage']>()
    .mockResolvedValueOnce({
      ...empty,
      cursor,
      removed: ['$gone'],
      items: [timelineItem('keep')],
      remaining_undecryptable_events: true,
    })
    .mockReturnValueOnce(deferred.promise);
  await open(read, () => Promise.resolve({ ...empty, items: [timelineItem('gone')] }));
  await fireEvent.click(screen.getByRole('button', { name: '读取全部历史' }));
  await waitFor(() => {
    expect(read).toHaveBeenCalledTimes(2);
  });
  await fireEvent.click(screen.getByRole('button', { name: '停止读取' }));
  deferred.resolve({ ...empty, items: [timelineItem('late')] });
  await deferred.promise;
  await waitFor(() => {
    expect(screen.getByText(/仅导出已读取结果/)).toBeEnabled();
  });
  expect(screen.getByText('keep')).toBeVisible();
  expect(screen.queryByText('gone')).toBeNull();
  expect(screen.queryByText('late')).toBeNull();
  expect(screen.getByText(/有加密事件无法解密/)).toBeVisible();
});

test('a non-advancing empty cross-room page stops the local search', async () => {
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  const readPage = vi.fn(() =>
    Promise.resolve({ items: [], cursor: { timestamp: 12, id: 2 }, session_only: false })
  );
  render(LocalHistoryResults, {
    props: { readPage, roomName: () => '', jump: vi.fn(), preview: vi.fn() },
  });
  expect(await screen.findByText('无法读取本机记录，请重试。')).toBeVisible();
  expect(readPage).toHaveBeenCalledTimes(2);
  expect(warn).toHaveBeenCalledOnce();
});

test('closing a query discards pending responses before reopening', async () => {
  const remote = Promise.withResolvers<Awaited<ReturnType<RoomHistoryExportContext['readPage']>>>();
  const read = vi.fn(() => remote.promise);
  await open(read);
  await fireEvent.click(screen.getByRole('button', { name: '读取全部历史' }));
  await waitFor(() => {
    expect(read).toHaveBeenCalledOnce();
  });
  await fireEvent.click(screen.getByRole('button', { name: '关闭聊天记录' }));
  remote.resolve({ ...empty, items: [timelineItem('expired')] });
  await remote.promise;
  await fireEvent.click(screen.getByRole('button', { name: '查看及导出聊天记录' }));
  expect(screen.queryByText('expired')).toBeNull();
  expect(screen.getByText(/尚未读取到记录/)).toBeVisible();
});
