// @vitest-environment happy-dom

import { act, fireEvent, render, within } from '@testing-library/svelte';
import { userEvent } from '@testing-library/user-event';
import { afterEach, assert, expect, test, vi } from 'vitest';

import RoomHistoryExportTools from './RoomHistoryExportTools.svelte';
import {
  HISTORY_EXPORT_CONTEXT,
  type RoomHistoryExportContext,
} from './room-history-export-context.js';
import { timelineItem } from './timeline/test-items.js';

afterEach(() => {
  vi.restoreAllMocks();
});

function openRoomHistory(
  readPage: RoomHistoryExportContext['readPage'],
  overrides: Partial<RoomHistoryExportContext> = {}
) {
  const context: RoomHistoryExportContext = {
    roomId: () => '!room:example.org',
    roomName: () => 'Room',
    timelineItems: () => [timelineItem('current', 'Current message')],
    reachesStart: () => false,
    reachesLatest: () => false,
    members: () => [],
    readPage,
    readCache: () => Promise.resolve({ items: [], cursor: null, has_undecryptable_events: false }),
    readAttachments: () => Promise.resolve({ items: [] }),
    clearCache: () => Promise.resolve(null),
    jumpToMessage: () => {},
    ...overrides,
  };
  const download = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:history');
  vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
  const panel = render(RoomHistoryExportTools, {
    context: new Map([[HISTORY_EXPORT_CONTEXT, context]]),
  });
  return { panel, download };
}

test('opens cached messages, jumps to originals, and clears only the current room', async () => {
  const readPage = vi.fn<RoomHistoryExportContext['readPage']>();
  const readCache = vi.fn<RoomHistoryExportContext['readCache']>().mockResolvedValue({
    items: [timelineItem('cached', 'Cached message')],
    cursor: null,
    has_undecryptable_events: false,
  });
  const clearCache = vi.fn<RoomHistoryExportContext['clearCache']>().mockResolvedValue(null);
  const jumpToMessage = vi.fn<RoomHistoryExportContext['jumpToMessage']>();
  const { panel } = openRoomHistory(readPage, { readCache, clearCache, jumpToMessage });
  const launch = panel.getByRole('button', { name: '查看及导出聊天记录' });
  await fireEvent.click(launch);
  const dialog = within(panel.getByRole('dialog'));
  const cached = await dialog.findByText('Cached message');
  const message = cached.closest('article');
  assert(message);
  await fireEvent.click(within(message).getByRole('button', { name: '跳转到消息' }));
  expect(jumpToMessage).toHaveBeenCalledExactlyOnceWith('$cached');
  expect(readPage).not.toHaveBeenCalled();

  await fireEvent.click(launch);
  await dialog.findByText('Cached message');
  await fireEvent.click(dialog.getByRole('button', { name: '清除缓存' }));
  expect(clearCache).not.toHaveBeenCalled();
  await fireEvent.click(dialog.getByRole('button', { name: '确认清除本房间的历史和搜索缓存' }));
  expect(clearCache).toHaveBeenCalledExactlyOnceWith({ room_id: '!room:example.org' });
  expect(dialog.queryByText('Cached message')).toBeNull();
  expect(dialog.queryByText('Current message')).toBeNull();
});

test('opening history allows immediate export of the current window without fetching', async () => {
  const readPage = vi.fn<RoomHistoryExportContext['readPage']>();
  const { panel, download } = openRoomHistory(readPage);
  await fireEvent.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const dialog = within(panel.getByRole('dialog'));
  await fireEvent.click(dialog.getByRole('button', { name: '导出已载入记录 ▾' }));
  await fireEvent.click(dialog.getByRole('button', { name: 'TXT (.txt)' }));

  expect(readPage).not.toHaveBeenCalled();
  const file = download.mock.calls[0]?.[0];
  assert(file instanceof Blob);
  expect(await file.text()).toContain('较早的记录尚未读完；尚未读到最新的记录');
  expect(await file.text()).toContain('Current message');

  readPage.mockResolvedValue({
    cursor: null,
    items: [timelineItem('all', 'All history')],
    has_undecryptable_events: false,
  });
  await fireEvent.click(dialog.getByRole('button', { name: '读取全部历史' }));
  await dialog.findByText('All history');
  expect(readPage).toHaveBeenCalledExactlyOnceWith({
    room_id: '!room:example.org',
    after: null,
    before: null,
    cursor: null,
    use_cache: true,
  });
});

test('scrolling an empty or short result does not shrink the history preview', async () => {
  const page = Promise.withResolvers<Awaited<ReturnType<RoomHistoryExportContext['readPage']>>>();
  const readPage = vi.fn<RoomHistoryExportContext['readPage']>(() => page.promise);
  const { panel, download } = openRoomHistory(readPage);
  await fireEvent.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const dialog = within(panel.getByRole('dialog'));
  const list = dialog.getByRole('region', { name: '聊天记录列表' });
  const search = dialog.getByRole('searchbox', { name: '搜索聊天记录' });
  const messages = () => list.querySelectorAll('article');
  await fireEvent.click(dialog.getByRole('button', { name: '读取全部历史' }));
  expect(messages()).toHaveLength(0);
  await fireEvent.scroll(list);
  await act(() => {
    page.resolve({
      items: Array.from({ length: 215 }, (_, index) =>
        timelineItem(String(index), `Record ${index}`, { timestamp: index + 1 })
      ),
      cursor: null,
      has_undecryptable_events: false,
    });
  });
  expect(messages()).toHaveLength(100);
  expect(messages()[0]).toHaveTextContent('Record 115');
  expect(messages()[99]).toHaveTextContent('Record 214');

  await fireEvent.input(search, { target: { value: 'Record 214' } });
  expect(messages()).toHaveLength(1);
  await fireEvent.scroll(list);
  await fireEvent.input(search, { target: { value: 'no match' } });
  expect(messages()).toHaveLength(0);
  await fireEvent.scroll(list);
  await fireEvent.input(search, { target: { value: '' } });
  expect(messages()).toHaveLength(100);

  Object.defineProperty(list, 'scrollHeight', { get: () => messages().length * 50 });
  expect(list.scrollTop).toBe(0);
  const earlier = dialog.getByRole('button', { name: '查看更早的记录（剩余 115 条）' });
  await fireEvent.click(earlier);
  expect(messages()).toHaveLength(200);
  expect(earlier).toHaveAccessibleName('查看更早的记录（剩余 15 条）');
  expect(messages()[0]).toHaveTextContent('Record 15');
  expect(list.scrollTop).toBe(5000);
  await fireEvent.click(dialog.getByRole('button', { name: '导出 215 条 ▾' }));
  await fireEvent.click(dialog.getByRole('button', { name: 'TXT (.txt)' }));
  const file = download.mock.lastCall?.[0];
  assert(file instanceof Blob);
  expect(await file.text()).toContain('Record 0');

  list.scrollTop = 0;
  await fireEvent.scroll(list);
  expect(messages()).toHaveLength(215);
  expect(earlier).not.toBeInTheDocument();
  expect(readPage).toHaveBeenCalledOnce();
});

test('Enter reveals earlier matches without requesting another cache page', async () => {
  const user = userEvent.setup();
  const readPage = vi.fn<RoomHistoryExportContext['readPage']>();
  const readCache = vi.fn<RoomHistoryExportContext['readCache']>().mockResolvedValue({
    items: Array.from({ length: 100 }, (_, index) =>
      timelineItem(String(index), `Cached ${index}`, { timestamp: index + 1 })
    ),
    cursor: { timestamp: 1, event_id: '$0' },
    has_undecryptable_events: false,
  });
  const { panel } = openRoomHistory(readPage, { readCache });
  await user.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const dialog = within(panel.getByRole('dialog'));
  const earlier = await dialog.findByRole('button', { name: '查看更早的记录（剩余 1 条）' });
  expect(dialog.queryByText('Current message')).toBeNull();
  earlier.focus();
  await user.keyboard('{Enter}');
  expect(dialog.getByText('Current message')).toBeVisible();
  expect(earlier).not.toBeInTheDocument();
  expect(readCache).toHaveBeenCalledOnce();
  expect(readPage).not.toHaveBeenCalled();
});

test('session-only cache still permits querying and saving history', async () => {
  const readPage = vi.fn<RoomHistoryExportContext['readPage']>().mockResolvedValue({
    cursor: null,
    items: [timelineItem('server', 'History from the server')],
    has_undecryptable_events: false,
  });
  const { panel, download } = openRoomHistory(readPage, {
    readCache: () =>
      Promise.resolve({
        cursor: null,
        items: [],
        has_undecryptable_events: false,
        session_only: true,
      }),
  });
  await fireEvent.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const dialog = within(panel.getByRole('dialog'));
  await dialog.findByText(/缓存仅在当前会话内保留/);

  await fireEvent.click(dialog.getByRole('button', { name: '读取全部历史' }));
  await dialog.findByText('History from the server');
  expect(readPage).toHaveBeenCalledOnce();
  expect(dialog.getByText(/缓存仅在当前会话内保留/)).toBeVisible();
  await fireEvent.click(dialog.getByRole('button', { name: '导出 1 条 ▾' }));
  await fireEvent.click(dialog.getByRole('button', { name: 'TXT (.txt)' }));
  const file = download.mock.lastCall?.[0];
  assert(file instanceof Blob);
  expect(await file.text()).toContain('History from the server');
});

test('the selected date range governs the same preview and export', async () => {
  const now = new Date();
  const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  const end = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1, 23, 59, 59, 999);
  const next = Promise.withResolvers<Awaited<ReturnType<RoomHistoryExportContext['readPage']>>>();
  const readPage = vi
    .fn<RoomHistoryExportContext['readPage']>()
    .mockResolvedValueOnce({
      items: [],
      cursor: { from: 'older', stop_at: '$stop', through: null },
      has_undecryptable_events: true,
    })
    .mockReturnValueOnce(next.promise);
  const readCache = vi.fn<RoomHistoryExportContext['readCache']>().mockImplementation(({ after }) =>
    Promise.resolve({
      items:
        after === null ? [] : [timelineItem('upper', 'Last message', { timestamp: end.getTime() })],
      cursor: null,
      has_undecryptable_events: false,
    })
  );
  const { panel, download } = openRoomHistory(readPage, { readCache });
  await fireEvent.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const dialog = within(panel.getByRole('dialog'));
  await fireEvent.click(dialog.getByRole('button', { name: '昨天' }));
  expect(readPage).not.toHaveBeenCalled();
  expect(dialog.queryByText('Current message')).toBeNull();
  await fireEvent.click(dialog.getByRole('button', { name: '查询' }));
  expect(readPage).toHaveBeenNthCalledWith(1, {
    room_id: '!room:example.org',
    after: start.getTime(),
    before: end.getTime(),
    cursor: null,
    use_cache: true,
  });
  expect(dialog.getByText('Last message')).toBeVisible();
  expect(dialog.getByRole('button', { name: /导出/ })).toBeDisabled();
  next.resolve({
    items: [
      timelineItem('lower', 'First message https://example.org/first', {
        timestamp: start.getTime(),
      }),
    ],
    cursor: null,
    has_undecryptable_events: false,
  });
  await dialog.findByText('First message https://example.org/first');
  expect(dialog.getByText('Last message')).toBeVisible();
  expect(dialog.getByRole('button', { name: '导出 2 条 ▾' })).toBeEnabled();
  expect(dialog.getByText(/查询完成 · 可读 2 条 · 有加密事件无法解密/)).toBeVisible();

  for (const format of ['TXT (.txt)', 'Markdown (.md)', 'HTML (.html)']) {
    await fireEvent.click(dialog.getByRole('button', { name: '导出 2 条 ▾' }));
    await fireEvent.click(dialog.getByRole('button', { name: format }));
    const file = download.mock.lastCall?.[0];
    assert(file instanceof Blob);
    const text = await file.text();
    expect(text).toContain('First message https://example.org/first');
    expect(text).toContain('Last message');
    expect(text).toContain('00:00 至');
    expect(text).toContain('有加密事件无法解密，未纳入结果');
    expect(text).not.toContain('未读完');
  }
  expect(readPage).toHaveBeenCalledTimes(2);
});

test.each([
  { failedPage: 0, label: '导出 2 条 ▾' },
  { failedPage: 1, label: '仅导出已读取结果 ▾' },
  { failedPage: 2, label: '仅导出已读取结果 ▾' },
])(
  'a failed history cache still allows dated export (failed server page: $failedPage)',
  async ({ failedPage, label }) => {
    vi.spyOn(console, 'warn').mockImplementation(() => {});
    const now = new Date();
    const start = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
    const end = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1, 23, 59, 59, 999);
    const cursor = { from: 'older', stop_at: '$stop', through: end.getTime() };
    const readPage = vi.fn<RoomHistoryExportContext['readPage']>();
    if (failedPage === 1) readPage.mockRejectedValueOnce(new Error('server offline'));
    readPage.mockResolvedValueOnce({
      items: [timelineItem('last', 'Last server message', { timestamp: end.getTime() })],
      cursor,
      has_undecryptable_events: true,
    });
    if (failedPage === 2) readPage.mockRejectedValueOnce(new Error('server offline'));
    if (failedPage === 0) {
      readPage.mockResolvedValueOnce({
        items: [timelineItem('first', 'First server message', { timestamp: start.getTime() })],
        cursor: null,
        has_undecryptable_events: false,
      });
    }
    const cachedCursor = { timestamp: end.getTime(), event_id: '$cached' };
    const readCache = vi
      .fn<RoomHistoryExportContext['readCache']>()
      .mockImplementation(({ after, cursor }) => {
        if (cursor) return Promise.reject(new Error('cache unavailable'));
        return Promise.resolve({
          items:
            after === null
              ? []
              : [
                  timelineItem('cached', 'Unconfirmed cached message', {
                    timestamp: end.getTime(),
                  }),
                ],
          cursor: after === null ? null : cachedCursor,
          has_undecryptable_events: false,
        });
      });
    const { panel, download } = openRoomHistory(readPage, { readCache });
    const launch = panel.getByRole('button', { name: '查看及导出聊天记录' });
    await fireEvent.click(launch);
    const dialog = within(panel.getByRole('dialog'));
    await fireEvent.click(dialog.getByRole('button', { name: '昨天' }));
    await fireEvent.click(dialog.getByRole('button', { name: '查询' }));
    await dialog.findByRole('button', { name: label });

    const params = {
      room_id: '!room:example.org',
      after: start.getTime(),
      before: end.getTime(),
      use_cache: false,
    };
    const requested = [[{ ...params, cursor: null }], [{ ...params, cursor }]];
    expect(readPage.mock.calls).toEqual(failedPage === 1 ? requested.slice(0, 1) : requested);
    expect(Boolean(dialog.queryByText('Unconfirmed cached message'))).toBe(failedPage === 1);
    const cacheCalls = readCache.mock.calls.length;
    await fireEvent.click(dialog.getByRole('button', { name: '关闭聊天记录' }));
    await fireEvent.click(launch);
    expect(readCache).toHaveBeenCalledTimes(cacheCalls);
    const readable = failedPage === 1 ? 'Unconfirmed cached message' : 'Last server message';
    expect(dialog.getByText(readable)).toBeVisible();
    await fireEvent.click(dialog.getByRole('button', { name: label }));
    await fireEvent.click(dialog.getByRole('button', { name: 'TXT (.txt)' }));
    const file = download.mock.lastCall?.[0];
    assert(file instanceof Blob);
    const text = await file.text();
    expect(text).toContain(readable);
    expect(text.includes('有加密事件无法解密，未纳入结果')).toBe(failedPage !== 1);
    expect(text.includes('First server message')).toBe(failedPage === 0);
    expect(text.includes('所选时段未读完')).toBe(failedPage !== 0);
  }
);

test('cancelled and stale results cannot complete or expand a partial export', async () => {
  const now = new Date();
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1, 12);
  const next = Promise.withResolvers<Awaited<ReturnType<RoomHistoryExportContext['readPage']>>>();
  const readPage = vi
    .fn<RoomHistoryExportContext['readPage']>()
    .mockResolvedValueOnce({
      items: [timelineItem('partial', 'Partial result', { timestamp: yesterday.getTime() })],
      cursor: { from: 'older', stop_at: '$stop', through: null },
      has_undecryptable_events: true,
    })
    .mockReturnValueOnce(next.promise)
    .mockResolvedValueOnce({
      items: [timelineItem('new', 'New result', { timestamp: Date.now() })],
      cursor: null,
      has_undecryptable_events: false,
    });
  const { panel, download } = openRoomHistory(readPage);
  await fireEvent.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const dialog = within(panel.getByRole('dialog'));
  await fireEvent.click(dialog.getByRole('button', { name: '昨天' }));
  await fireEvent.click(dialog.getByRole('button', { name: '查询' }));
  await dialog.findByText('Partial result');
  await fireEvent.click(dialog.getByRole('button', { name: '停止读取' }));
  await fireEvent.click(dialog.getByRole('button', { name: '仅导出已读取结果 ▾' }));
  await fireEvent.click(dialog.getByRole('button', { name: 'TXT (.txt)' }));
  const file = download.mock.calls[0]?.[0];
  assert(file instanceof Blob);
  expect(await file.text()).toContain('所选时段未读完');
  expect(await file.text()).toContain('有加密事件无法解密，未纳入结果');

  await fireEvent.click(dialog.getByRole('button', { name: '今天' }));
  expect(dialog.queryByText('Partial result')).toBeNull();
  expect(dialog.getByText('查询后显示所选时段的记录')).toBeVisible();
  await fireEvent.click(dialog.getByRole('button', { name: '查询' }));
  await dialog.findByText('New result');
  await act(() => {
    next.resolve({
      items: [timelineItem('stale', 'Stale result', { timestamp: Date.now() })],
      cursor: null,
      has_undecryptable_events: true,
    });
  });
  expect(dialog.getByText('查询完成 · 共 1 条')).toBeVisible();
  expect(dialog.queryByText('Stale result')).toBeNull();
  expect(dialog.queryByText(/无法解密/)).toBeNull();
});

test('queries local text files first and only downloads missing matches on demand', async () => {
  const attachment = {
    source: 'mxc://example.org/daily',
    filename: 'daily.md',
    mime: 'text/markdown',
    size: 200,
  };
  const ids = ['cached', 'remote', 'remaining'];
  const files = ids.map((id) => ({
    ...timelineItem(id),
    content: {
      ...attachment,
      kind: 'file' as const,
      caption: null,
      html: null,
      external_url: null,
    },
  }));
  const pending =
    Promise.withResolvers<Awaited<ReturnType<RoomHistoryExportContext['readAttachments']>>>();
  const readAttachments = vi.fn<RoomHistoryExportContext['readAttachments']>((params) => {
    if (params.download) return pending.promise;
    return Promise.resolve({
      items: params.event_ids.map((event_id) => ({
        event_id,
        file: attachment,
        cached: event_id === '$cached',
        hit:
          event_id === '$cached' && params.query === '预算'
            ? { snippet: '今年预算已发布', start: 2 }
            : null,
      })),
    });
  });
  const readPage = vi.fn<RoomHistoryExportContext['readPage']>();
  const { panel, download } = openRoomHistory(readPage, {
    timelineItems: () => files,
    readAttachments,
  });
  await fireEvent.click(panel.getByRole('button', { name: '查看及导出聊天记录' }));
  const searchTextAttachments = panel.getByRole('checkbox', { name: /搜索文本附件内容/ });
  expect(searchTextAttachments).not.toBeChecked();
  await fireEvent.input(panel.getByLabelText('搜索聊天记录'), { target: { value: '预算' } });
  expect(panel.queryByText('今年预算已发布')).toBeNull();
  expect(readAttachments).not.toHaveBeenCalled();
  await fireEvent.click(searchTextAttachments);
  await panel.findByText('今年预算已发布');
  expect(readAttachments.mock.calls.every(([params]) => !params.download)).toBe(true);
  await fireEvent.click(panel.getByRole('button', { name: '补读文本附件（2）' }));
  expect(readAttachments.mock.calls.at(-1)?.[0]).toMatchObject({
    download: true,
    room_id: '!room:example.org',
    query: '预算',
  });
  await fireEvent.click(searchTextAttachments);
  await act(() => {
    pending.resolve({
      items: [
        {
          event_id: '$remote',
          file: attachment,
          cached: true,
          hit: { snippet: '过期预算', start: 2 },
        },
      ],
    });
  });
  expect(panel.queryByText('今年预算已发布')).toBeNull();
  expect(panel.queryByText('过期预算')).toBeNull();
  expect(panel.queryByRole('button', { name: /补读文本附件/ })).toBeNull();
  expect(readAttachments.mock.calls.filter(([params]) => params.download)).toHaveLength(1);
  expect(readPage).not.toHaveBeenCalled();
  await fireEvent.click(searchTextAttachments);
  await panel.findByText('今年预算已发布');
  await fireEvent.click(panel.getByRole('button', { name: /导出已载入记录/ }));
  await fireEvent.click(panel.getByRole('button', { name: 'TXT (.txt)' }));
  const exported = download.mock.lastCall?.[0];
  assert(exported instanceof Blob);
  const contents = await exported.text();
  expect(contents).toContain('daily.md');
  expect(contents).not.toContain('今年预算已发布');
  expect(contents).not.toContain(attachment.source);
});
