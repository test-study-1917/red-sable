// @vitest-environment happy-dom

import { act, fireEvent, render } from '@testing-library/svelte';
import { afterEach, expect, test, vi } from 'vitest';
import type { Rpc, RpcResult } from '#src/generated/protocol';
import LocalHistoryResults from './LocalHistoryResults.svelte';

type ReadPage = Rpc['timeline']['historyLocal'];
const first: RpcResult<ReadPage> = {
  cursor: { id: 2, timestamp: 42 },
  session_only: false,
  items: [
    {
      room_id: '!one:example.org',
      event_id: '$one',
      sender: '@alice:example.org',
      sender_name: 'Alice',
      body: '预算',
      attachment: null,
      timestamp: 42,
      kind: 'message',
      links: [],
    },
  ],
};
const last: RpcResult<ReadPage> = {
  cursor: null,
  session_only: false,
  items: [{ ...first.items[0], room_id: '!two:example.org', event_id: '$two', body: '二期预算' }],
};

afterEach(() => vi.restoreAllMocks());

function preview(readPage: ReadPage) {
  const jump = vi.fn();
  const openFile = vi.fn();
  const view = render(LocalHistoryResults, {
    readPage,
    roomName: (id: string) => id,
    jump,
    preview: openFile,
  });
  return { view, jump, openFile };
}

test('skips empty filtered pages without losing the result’s room or querying history', async () => {
  const read = vi
    .fn<ReadPage>()
    .mockResolvedValueOnce(first)
    .mockResolvedValueOnce({ ...first, items: [] })
    .mockResolvedValueOnce(last);
  const { view, jump } = preview(read);
  await view.findByText('预算');
  await fireEvent.input(view.getByLabelText('关键词'), { target: { value: '二期' } });
  await fireEvent.click(view.getByRole('button', { name: '查找' }));
  await view.findByText('二期预算');
  expect(read.mock.calls[2]?.[0]).toMatchObject({
    cursor: first.cursor,
    filter: { query: '二期', sender: '', kind: null, search_text_attachments: false },
  });
  expect(view.getByText('!two:example.org')).toBeInTheDocument();
  await fireEvent.click(view.getByRole('button', { name: '跳转到消息' }));
  expect(jump).toHaveBeenCalledWith('!two:example.org', '$two');
});

test.each(['stop', 'close'] as const)(
  '%s cancels a multi-page export without downloading a partial file',
  async (action) => {
    const pending = Promise.withResolvers<RpcResult<ReadPage>>();
    const read = vi
      .fn<ReadPage>()
      .mockResolvedValueOnce(first)
      .mockResolvedValueOnce(first)
      .mockReturnValueOnce(pending.promise);
    const download = vi.spyOn(URL, 'createObjectURL');
    const { view } = preview(read);
    await view.findByText('预算');
    await fireEvent.click(view.getByRole('button', { name: '导出全部匹配记录' }));
    await vi.waitFor(() => {
      expect(read).toHaveBeenCalledTimes(3);
    });
    if (action === 'stop') await fireEvent.click(view.getByRole('button', { name: '停止导出' }));
    if (action === 'close') view.unmount();
    await act(() => {
      pending.resolve(last);
    });
    expect(download).not.toHaveBeenCalled();
  }
);

test('opens a cross-room text hit with the matching room, original file and search term', async () => {
  const attachment = {
    event_id: '$one',
    file: { filename: 'news.txt', source: 'mxc://example.org/daily', mime: 'text/plain', size: 42 },
    cached: true,
    hit: { snippet: '年度预算', start: 2 },
  };
  const read = vi
    .fn<ReadPage>()
    .mockResolvedValueOnce(first)
    .mockResolvedValueOnce({
      ...first,
      items: [{ ...first.items[0], body: 'news.txt', kind: 'file', attachment }],
    });
  const { view, openFile, jump } = preview(read);
  await view.findByText('预算');
  const searchTextAttachments = view.getByRole('checkbox', { name: /搜索文本附件内容/ });
  expect(searchTextAttachments).not.toBeChecked();
  await fireEvent.input(view.getByLabelText('关键词'), { target: { value: ' 预算 ' } });
  await fireEvent.click(searchTextAttachments);
  await fireEvent.click(view.getByRole('button', { name: '查找' }));
  await fireEvent.click(await view.findByRole('button', { name: '年度预算' }));
  expect(read.mock.lastCall?.[0].filter.search_text_attachments).toBe(true);
  expect(openFile).toHaveBeenCalledWith('!one:example.org', attachment, '预算');
  expect(jump).not.toHaveBeenCalled();
});
