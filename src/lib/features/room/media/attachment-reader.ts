import { getContext, setContext } from 'svelte';

import type { RoomAttachmentContentView, SelectedQuote } from '#src/generated/protocol';
import { isPdfAttachment } from '#lib/ui/pdf-attachment.js';
import type { OpenRoomSearch } from '../room-panels.svelte';

export type ReaderFile = Omit<Extract<RoomAttachmentContentView, { kind: 'file' }>, 'kind'>;

export interface OpenDocument {
  eventId: string;
  file: ReaderFile;
  galleryIndex?: number;
  mode?: 'source' | 'rendered';
  quote?: SelectedQuote;
}

interface AttachmentReaderContext {
  open: (document: OpenDocument) => void;
  find: OpenRoomSearch;
  readonly canPost: boolean;
  insertQuote: (text: string) => void;
  reply: (eventId: string, quote: SelectedQuote) => void;
  copyLink: (eventId: string, roomId: string) => void;
  forward: (eventId: string, roomId: string) => void;
  canForward: (eventId: string) => boolean;
}

const readerKey = Symbol('attachment-reader');

export function provideAttachmentReader(reader: AttachmentReaderContext): void {
  setContext(readerKey, reader);
}

export function getAttachmentReader(): AttachmentReaderContext | undefined {
  return getContext<AttachmentReaderContext | undefined>(readerKey);
}

export function isDocxAttachment(file: ReaderFile): boolean {
  return (
    file.filename.toLowerCase().endsWith('.docx') ||
    /^application\/vnd\.openxmlformats-officedocument\.wordprocessingml\.document(?:\s*;|$)/i.test(
      file.mime ?? ''
    )
  );
}

export function readableFile(file: ReaderFile): boolean {
  return (
    isPdfAttachment(file.mime, file.filename) ||
    isDocxAttachment(file) ||
    /\.(?:txt|md|markdown)$/i.test(file.filename) ||
    /^text\/(?:plain|markdown|x-markdown)(?:\s*;|$)/i.test(file.mime ?? '')
  );
}
