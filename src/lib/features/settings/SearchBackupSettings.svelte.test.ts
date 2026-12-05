// @vitest-environment happy-dom

import { act, render, screen } from '@testing-library/svelte';
import { userEvent } from '@testing-library/user-event';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import type { CoreEvent, Rpc } from '#src/generated/protocol';
import { CoreError } from '#src/transport';

vi.mock('#lib/core/context.js');
const native = vi.hoisted(() => ({
  isTauri: false,
  writeFile:
    vi.fn<(name: string, contents: Uint8Array, options: { append: boolean }) => Promise<void>>(),
  remove: vi.fn(),
  save: vi.fn(),
}));
vi.mock('@tauri-apps/api/core', async (original) => ({
  ...(await original<typeof import('@tauri-apps/api/core')>()),
  isTauri: () => native.isTauri,
}));
vi.mock('@tauri-apps/plugin-os', () => ({ type: () => 'ios' }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ save: native.save }));
vi.mock('@tauri-apps/plugin-fs', () => ({
  BaseDirectory: { Document: 6 },
  writeFile: native.writeFile,
  remove: native.remove,
}));
vi.mock('#lib/platform/files.js', () => ({
  pickFiles: vi.fn(),
  savesNatively: () => false,
}));

import { core as baseCore } from '#lib/core/__mocks__/context.js';
import { pickFiles } from '#lib/platform/files.js';
import { saveSearchBackup } from '#lib/search/search-backup.js';
import SearchBackupApproval from './SearchBackupApproval.svelte';
import SearchBackupSettings from './SearchBackupSettings.svelte';

const rpc = {
  exportStart: vi.fn<Rpc['search_backup']['exportStart']>(),
  exportNext: vi.fn<Rpc['search_backup']['exportNext']>(),
  inspect: vi.fn<Rpc['search_backup']['inspect']>(),
  importStart: vi.fn<Rpc['search_backup']['importStart']>(),
  importChunk: vi.fn<Rpc['search_backup']['importChunk']>(),
  importCheck: vi.fn<Rpc['search_backup']['importCheck']>(),
  importFinish: vi.fn<Rpc['search_backup']['importFinish']>(),
  cancel: vi.fn<Rpc['search_backup']['cancel']>(),
  request: vi.fn<Rpc['search_backup']['request']>(),
  requests: vi.fn<Rpc['search_backup']['requests']>(),
  respond: vi.fn<Rpc['search_backup']['respond']>(),
};
let listener: (event: CoreEvent) => void;
const core = Object.assign(baseCore, {
  session: { account_id: 'account' },
  rpc: { search_backup: rpc },
  subscribeEvents(callback: (event: CoreEvent) => void) {
    listener = callback;
    return () => {};
  },
});

const file = new File(['header\nfirst\nfinal\n'], 'test.sable-search-backup');
const id = { operation_id: 'operation' };

beforeEach(() => {
  native.isTauri = false;
  core.session = { account_id: 'account' };
  vi.mocked(pickFiles).mockResolvedValue([file]);
  rpc.exportStart.mockResolvedValue({ ...id, header: 'header', recovery_key: 'SABLE-generated' });
  rpc.exportNext
    .mockResolvedValueOnce({ chunk: 'first', done: false })
    .mockResolvedValueOnce({ chunk: 'final', done: true });
  rpc.inspect.mockResolvedValue({ backup_id: 'backup', source_device_id: 'DEVICE' });
  rpc.importStart.mockResolvedValue(id);
  rpc.importCheck.mockResolvedValue(null);
  rpc.importChunk.mockResolvedValue(null);
  rpc.importFinish.mockResolvedValue(null);
  rpc.cancel.mockResolvedValue(null);
  rpc.request.mockResolvedValue(null);
  rpc.requests.mockResolvedValue({ requests: [] });
  rpc.respond.mockResolvedValue(null);
  native.writeFile.mockResolvedValue(undefined);
  native.remove.mockResolvedValue(undefined);
});

afterEach(() => {
  vi.resetAllMocks();
  vi.unstubAllGlobals();
});

test('writes encrypted backup chunks with backpressure and then shows the recovery key', async () => {
  const writes: string[] = [];
  const write = vi.fn((line: string) => {
    writes.push(line);
  });
  const close = vi.fn();
  vi.stubGlobal(
    'showSaveFilePicker',
    vi.fn(() => Promise.resolve({ createWritable: () => ({ write, close }) }))
  );
  render(SearchBackupSettings);
  await userEvent.click(screen.getByRole('button', { name: 'Save backup' }));

  expect(await screen.findByLabelText('Backup recovery key')).toHaveValue('SABLE-generated');
  expect(writes).toEqual(['header\n', 'first\n', 'final\n']);
  expect(write.mock.invocationCallOrder[0]).toBeLessThan(
    rpc.exportNext.mock.invocationCallOrder[0]
  );
  expect(write.mock.invocationCallOrder[1]).toBeLessThan(
    rpc.exportNext.mock.invocationCallOrder[1]
  );
  expect(close).toHaveBeenCalledOnce();
});

test.each([
  { destination: null, key: null },
  { destination: '/selected/sable-search.sable-search-backup', key: 'SABLE-generated' },
])(
  'iOS cleans up the completed staged file after the save dialog ($destination)',
  async ({ destination, key }) => {
    native.isTauri = true;
    native.save.mockResolvedValue(destination);

    await expect(saveSearchBackup(rpc, new AbortController().signal)).resolves.toBe(key);

    const names = native.writeFile.mock.calls.map(([name]) => name);
    expect(names).toHaveLength(3);
    expect(names[0]).toMatch(/^sable-search-.+\.sable-search-backup$/);
    expect(new Set(names).size).toBe(1);
    expect(native.writeFile.mock.calls.map(([, bytes]) => new TextDecoder().decode(bytes))).toEqual(
      ['header\n', 'first\n', 'final\n']
    );
    expect(native.writeFile.mock.invocationCallOrder[2]).toBeLessThan(
      native.save.mock.invocationCallOrder[0]
    );
    expect(native.save).toHaveBeenCalledExactlyOnceWith({ defaultPath: names[0] });
    expect(native.remove.mock.invocationCallOrder[0]).toBeGreaterThan(
      native.save.mock.invocationCallOrder[0]
    );
    expect(native.remove).toHaveBeenCalledExactlyOnceWith(names[0], { baseDir: 6 });
  }
);

test('validates the whole file before a recovery key restore merges any rows', async () => {
  render(SearchBackupSettings);
  await userEvent.click(screen.getByRole('button', { name: 'Choose backup file' }));
  await userEvent.type(await screen.findByLabelText('Backup recovery key'), 'SABLE-key');
  await userEvent.click(screen.getByRole('button', { name: 'Restore with key' }));

  expect(await screen.findByText('The search index was restored.')).toBeInTheDocument();
  expect(rpc.inspect).toHaveBeenCalledWith({ header: 'header' });
  expect(rpc.importStart).toHaveBeenCalledWith({ header: 'header', recovery_key: 'SABLE-key' });
  expect(rpc.importChunk.mock.calls.map(([params]) => params.chunk)).toEqual([
    'first',
    'final',
    'first',
    'final',
  ]);
  expect(rpc.importChunk.mock.invocationCallOrder[1]).toBeLessThan(
    rpc.importCheck.mock.invocationCallOrder[0]
  );
  expect(rpc.importCheck.mock.invocationCallOrder[0]).toBeLessThan(
    rpc.importChunk.mock.invocationCallOrder[2]
  );
});

test('shows a wrong-account error before any restore or approval request', async () => {
  rpc.inspect.mockRejectedValueOnce(new CoreError({ code: 'search_backup_wrong_account' }));
  render(SearchBackupSettings);
  await userEvent.click(screen.getByRole('button', { name: 'Choose backup file' }));

  expect(
    await screen.findByText('This backup belongs to a different Matrix account.')
  ).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: 'Ask the original device' })).toBeNull();
  expect(rpc.importStart).not.toHaveBeenCalled();
});

test('an approved source reply unlocks only the selected backup on an explicit restore', async () => {
  render(SearchBackupSettings);
  await userEvent.click(screen.getByRole('button', { name: 'Choose backup file' }));
  await userEvent.click(await screen.findByRole('button', { name: 'Ask the original device' }));
  expect(rpc.request).toHaveBeenCalledWith({ header: 'header' });
  expect(await screen.findByText(/Open Sable on DEVICE/)).toBeInTheDocument();
  await act(() => {
    listener({ type: 'search_backup_response', backup_id: 'other', approved: true });
  });
  expect(screen.queryByRole('button', { name: 'Restore approved backup' })).toBeNull();
  await act(() => {
    listener({ type: 'search_backup_response', backup_id: 'backup', approved: true });
  });
  expect(rpc.importStart).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole('button', { name: 'Restore approved backup' }));
  expect(await screen.findByText('The search index was restored.')).toBeInTheDocument();
  expect(rpc.importStart).toHaveBeenCalledWith({ header: 'header', recovery_key: null });
});

test('the source dialog sends approval only when the user approves that request', async () => {
  rpc.requests.mockResolvedValueOnce({
    requests: [{ request_id: 'request', backup_id: 'backup', device_id: 'DEVICE' }],
  });
  render(SearchBackupApproval);
  expect(
    await screen.findByText(/Device DEVICE asked to restore backup backup/)
  ).toBeInTheDocument();
  expect(rpc.respond).not.toHaveBeenCalled();

  await userEvent.click(screen.getByRole('button', { name: 'Approve' }));
  expect(rpc.respond).toHaveBeenCalledExactlyOnceWith({ request_id: 'request', approved: true });
});
