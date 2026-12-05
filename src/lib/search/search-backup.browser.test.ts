import { afterEach, expect, test, vi } from 'vitest';
import type { Rpc } from '#src/generated/protocol';
import { saveSearchBackup } from './search-backup.js';

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

test('downloads a complete backup from browser storage when there is no save picker', async () => {
  vi.stubGlobal('showSaveFilePicker', undefined);
  const root = await navigator.storage.getDirectory();
  const existing = new Set<string>();
  for await (const name of root.keys()) existing.add(name);
  let download: Promise<string> | undefined;
  const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(function (
    this: HTMLAnchorElement
  ) {
    expect(this.download).toBe('sable-search.sable-search-backup');
    download = fetch(this.href).then((response) => response.text());
  });
  const exportNext = vi
    .fn<Rpc['search_backup']['exportNext']>()
    .mockResolvedValueOnce({ chunk: 'ciphertext', done: false })
    .mockResolvedValueOnce({ chunk: 'authenticated-end', done: true });

  try {
    const key = await saveSearchBackup(
      {
        exportStart: () =>
          Promise.resolve({
            operation_id: 'export',
            header: 'header',
            recovery_key: 'SABLE-key',
          }),
        exportNext,
        cancel: () => Promise.resolve(null),
      },
      new AbortController().signal
    );

    expect(key).toBe('SABLE-key');
    expect(click).toHaveBeenCalledOnce();
    expect(await download).toBe('header\nciphertext\nauthenticated-end\n');
    const temporary: string[] = [];
    for await (const name of root.keys()) {
      if (!existing.has(name) && name.startsWith('search-backup-')) temporary.push(name);
    }
    expect(temporary).toHaveLength(1);
  } finally {
    for await (const name of root.keys()) {
      if (!existing.has(name) && name.startsWith('search-backup-')) {
        await root.removeEntry(name);
      }
    }
  }
});
