import type { Rpc } from '#src/generated/protocol';
import { CoreError } from '#src/transport';
import { saveUrl, savesNatively } from '#lib/platform/files.js';
import { isTauri } from '@tauri-apps/api/core';

const FILE_EXTENSION = 'sable-search-backup';
const FILE_NAME = `sable-search.${FILE_EXTENSION}`;
const READ_BYTES = 128 * 1024;
const MAX_LINE = 900_000;
const MAX_HEADER = 4096;
const MIME = 'application/octet-stream';

type BackupRpc = Rpc['search_backup'];
type ExportRpc = Pick<BackupRpc, 'exportStart' | 'exportNext' | 'cancel'>;

async function* lines(file: Blob): AsyncGenerator<string> {
  const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
  let pending = '';
  for (let offset = 0; offset < file.size; offset += READ_BYTES) {
    const bytes = await file.slice(offset, offset + READ_BYTES).arrayBuffer();
    pending += decoder.decode(bytes, { stream: offset + READ_BYTES < file.size });
    let start = 0;
    let end = pending.indexOf('\n');
    while (end !== -1) {
      if (end - start > MAX_LINE) throw invalidBackup();
      yield pending.slice(start, end);
      start = end + 1;
      end = pending.indexOf('\n', start);
    }
    pending = pending.slice(start);
    if (pending.length > MAX_LINE) throw invalidBackup();
  }
  if (pending) yield pending;
}

function invalidBackup(): CoreError {
  return new CoreError({ code: 'invalid_backup', report: null });
}

export async function readSearchBackupHeader(file: Blob): Promise<string> {
  for await (const header of lines(file)) {
    if (header.length > MAX_HEADER) throw invalidBackup();
    return header;
  }
  throw invalidBackup();
}

export async function saveSearchBackup(
  rpc: ExportRpc,
  signal: AbortSignal
): Promise<string | null> {
  if (isTauri()) {
    const { type } = await import('@tauri-apps/plugin-os');
    const os = type();
    const encoder = new TextEncoder();
    const name = `sable-search-${crypto.randomUUID()}.${FILE_EXTENSION}`;
    if (os === 'android') {
      const fs = await import('tauri-plugin-android-fs-api');
      const file = await fs.createNewPublicFile(fs.PublicGeneralPurposeDir.Download, name, MIME, {
        isPending: true,
        requestPermission: true,
      });
      try {
        const stream = await fs.openWriteFileStream(file, { signal });
        const writer = stream.getWriter();
        try {
          const key = await exportSearchBackup(rpc, signal, (line) =>
            writer.write(encoder.encode(line))
          );
          await writer.close();
          await fs.setPublicFilePending(file, false);
          await fs.scanPublicFile(file);
          return key;
        } catch (error) {
          await writer.abort().catch(() => {});
          throw error;
        } finally {
          writer.releaseLock();
        }
      } catch (error) {
        await fs.removeFile(file).catch(() => {});
        throw error;
      }
    }

    if (os === 'ios') {
      const [{ save }, { BaseDirectory, remove, writeFile }] = await Promise.all([
        import('@tauri-apps/plugin-dialog'),
        import('@tauri-apps/plugin-fs'),
      ]);
      // The iOS dialog exports the file of this name from Documents.
      const baseDir = BaseDirectory.Document;
      let append = false;
      try {
        const key = await exportSearchBackup(rpc, signal, async (line) => {
          await writeFile(name, encoder.encode(line), { baseDir, append });
          append = true;
        });
        signal.throwIfAborted();
        return (await save({ defaultPath: name })) === null ? null : key;
      } finally {
        await remove(name, { baseDir }).catch(() => {});
      }
    }
  }
  const picker = window as Window & {
    showSaveFilePicker?: (options: { suggestedName: string }) => Promise<FileSystemFileHandle>;
  };
  if (picker.showSaveFilePicker) {
    const file = await picker
      .showSaveFilePicker({ suggestedName: FILE_NAME })
      .catch((error: unknown) => {
        if (error instanceof DOMException && error.name === 'AbortError') return null;
        if (error instanceof DOMException && error.name === 'SecurityError') return undefined;
        throw error;
      });
    if (file === null) return null;
    if (file) return writeSearchBackup(rpc, signal, await file.createWritable());
  }

  if (
    !savesNatively() &&
    typeof FileSystemFileHandle !== 'undefined' &&
    typeof FileSystemFileHandle.prototype.createWritable === 'function'
  ) {
    const directory = await navigator.storage.getDirectory().catch(() => null);
    if (directory) {
      const name = `search-backup-${crypto.randomUUID()}.tmp`;
      const file = await directory.getFileHandle(name, { create: true });
      const remove = () => directory.removeEntry(name).catch(() => {});
      try {
        const key = await writeSearchBackup(rpc, signal, await file.createWritable());
        signal.throwIfAborted();
        const saved = await downloadBackup(await file.getFile());
        // Allow the browser download to open the file before removing its temporary entry.
        setTimeout(() => void remove(), 60_000);
        return saved ? key : null;
      } catch (error) {
        await remove();
        throw error;
      }
    }
  }

  const parts: string[] = [];
  const key = await exportSearchBackup(rpc, signal, (line) => {
    parts.push(line);
  });
  signal.throwIfAborted();
  return (await downloadBackup(new Blob(parts, { type: MIME }))) ? key : null;
}

async function writeSearchBackup(
  rpc: ExportRpc,
  signal: AbortSignal,
  file: FileSystemWritableFileStream
): Promise<string> {
  try {
    const key = await exportSearchBackup(rpc, signal, (line) => file.write(line));
    signal.throwIfAborted();
    await file.close();
    return key;
  } catch (error) {
    await file.abort().catch(() => {});
    throw error;
  }
}

async function exportSearchBackup(
  rpc: ExportRpc,
  signal: AbortSignal,
  write: (line: string) => Promise<void> | void
): Promise<string> {
  signal.throwIfAborted();
  const { operation_id, header, recovery_key } = await rpc.exportStart({});
  try {
    await write(`${header}\n`);
    for (;;) {
      signal.throwIfAborted();
      const { chunk, done } = await rpc.exportNext({ operation_id });
      signal.throwIfAborted();
      await write(`${chunk}\n`);
      if (done) return recovery_key;
    }
  } finally {
    await rpc.cancel({ operation_id }).catch(() => {});
  }
}

async function downloadBackup(file: Blob): Promise<boolean> {
  const url = URL.createObjectURL(file);
  try {
    const outcome = await saveUrl(url, FILE_NAME);
    if (outcome === 'failed') throw new Error('Could not save the backup file');
    return outcome === 'saved';
  } finally {
    setTimeout(() => {
      URL.revokeObjectURL(url);
    }, 60_000);
  }
}

export async function restoreSearchBackup(
  rpc: Pick<BackupRpc, 'importStart' | 'importChunk' | 'importCheck' | 'importFinish' | 'cancel'>,
  file: Blob,
  header: string,
  recovery_key: string | null,
  signal: AbortSignal
): Promise<void> {
  signal.throwIfAborted();
  const { operation_id } = await rpc.importStart({ header, recovery_key });
  try {
    for (const pass of ['validate', 'merge'] as const) {
      let first = true;
      for await (const chunk of lines(file)) {
        signal.throwIfAborted();
        if (first) {
          if (chunk !== header) throw invalidBackup();
          first = false;
          continue;
        }
        await rpc.importChunk({ operation_id, chunk });
      }
      signal.throwIfAborted();
      if (pass === 'validate') await rpc.importCheck({ operation_id });
    }
    await rpc.importFinish({ operation_id });
  } finally {
    await rpc.cancel({ operation_id }).catch(() => {});
  }
}
