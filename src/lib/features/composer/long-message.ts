import type { Node as ProseMirrorNode } from 'prosemirror-model';

import type { SelectedQuote } from '#src/generated/protocol';
import { graphemes, truncateGraphemes } from '#lib/graphemes.js';
import { i18n } from '#lib/i18n.js';
import { composerSchema } from './editor/schema';
import {
  atomText,
  composerMarkdown,
  plainTextOf,
  richFromPlain,
  serializeComposer,
  type ComposerMessage,
} from './editor/serialize';

export type LongMessageChoice =
  | { mode: 'file'; file: File; remember: boolean }
  | { mode: 'split'; parts: ComposerMessage[]; title: string | null; remember: boolean };

const encoder = new TextEncoder();

export function messageBytes(message: ComposerMessage): number {
  return encoder.encode(
    JSON.stringify({
      msgtype: 'm.text',
      body: message.body,
      format: message.formatted ? 'org.matrix.custom.html' : undefined,
      formatted_body: message.formatted ?? undefined,
      'm.mentions': message.mentions,
      image_source_packs: message.imageSourcePacks,
    })
  ).length;
}

// The full event also needs room for metadata, and encrypted payloads expand in base64.
export function messageBudget(encrypted: boolean | null, quote?: SelectedQuote): number {
  return (encrypted ? 44 : 60) * 1024 - (quote ? encoder.encode(JSON.stringify(quote)).length : 0);
}

function articleTitle(doc: ProseMirrorNode) {
  const { paragraph, heading, hard_break: hardBreak } = composerSchema.nodes;
  const missing = { title: '', bodyStart: 0 };
  let start = 0;
  for (const block of doc.children) {
    if (block.type !== paragraph && block.type !== heading) return missing;
    let offset = 0;
    let end = 0;
    for (let index = 0; index <= block.childCount; index += 1) {
      const child = block.maybeChild(index);
      if (child && child.type !== hardBreak) {
        end += child.nodeSize;
        continue;
      }
      const text = block.textBetween(offset, end, '', atomText).trim();
      const next = child ? start + end + 2 : start + block.nodeSize;
      if (text) {
        if (text.length > 200 || next >= doc.content.size) return missing;
        return { title: text, bodyStart: next };
      }
      end += 1;
      offset = end;
    }
    start += block.nodeSize;
  }
  return missing;
}

function boundary(doc: ProseMirrorNode, from: number, to: number): number {
  if (to >= doc.content.size) return doc.content.size;
  const near = from + Math.floor((to - from) * 0.8);
  const end = doc.resolve(to);
  const block = end.before(1);
  if (block > from && block >= near) return block;
  let paragraph = 0;
  let sentence = 0;
  doc.nodesBetween(near, to, (node, pos) => {
    if (node.type === composerSchema.nodes.hard_break) paragraph = pos + 1;
    if (!node.isText || !node.text) return;
    const start = Math.max(near, pos);
    const tail = node.text.slice(start - pos, to - pos);
    for (const mark of tail.matchAll(/[。！？!?\n]|\.\s/gu))
      sentence = start + mark.index + mark[0].length;
  });
  if (paragraph || sentence) return paragraph || sentence;
  if (!end.textOffset) return to;
  const text = end.parent.child(end.index()).text;
  if (!text) return to;
  const segment = graphemes.segment(text).containing(end.textOffset);
  return segment ? to - end.textOffset + segment.index : to;
}

function splitMessages(doc: ProseMirrorNode, start: number, budget: number, bytes: number) {
  const parts: ComposerMessage[] = [];
  const length = doc.content.size;
  let from = start;
  let step = Math.ceil((length * budget) / bytes);
  while (from < length) {
    let lower = from;
    let upper = Math.min(length, from + budget);
    let candidate = Math.min(upper, from + step);
    let best: ComposerMessage | null = null;
    while (lower < upper) {
      const to = boundary(doc, from, candidate);
      if (to <= lower) {
        if (candidate === upper) break;
        candidate = upper;
        continue;
      }
      const message = serializeComposer(doc.cut(from, to));
      const size = messageBytes(message);
      if (size > budget) {
        upper = to - 1;
        candidate = Math.max(
          lower + 1,
          Math.min(upper, from + Math.floor(((to - from) * budget) / size))
        );
        continue;
      }
      lower = to;
      best = message;
      if (to === length || size > budget * 0.85 || candidate === upper) break;
      candidate = Math.min(upper, from + Math.ceil(((to - from) * budget) / size));
    }
    if (!best) return [];
    if (best.body) parts.push(best);
    step = lower - from;
    from = lower;
  }
  return parts;
}

export function longMessage(
  doc: ProseMirrorNode,
  rich: boolean,
  message: ComposerMessage,
  budget: number,
  force = false
) {
  const bytes = messageBytes(message);
  if (!force && bytes <= budget) return null;

  const source = rich ? composerMarkdown(doc) : plainTextOf(doc);
  const parsed = rich || !message.formatted ? doc : richFromPlain(doc);
  const { title, bodyStart } = articleTitle(parsed);
  const stem = truncateGraphemes(title, 60)
    .replaceAll(/[\\/:*?"<>|]/gu, '-')
    .trim();
  const name = (stem || i18n.t('composer.longFileName')) + '.md';
  const file = new File([source], name, { type: 'text/markdown' });
  const limit = force ? Math.min(budget, Math.floor(bytes / 2)) : budget;
  return {
    doc,
    budget,
    rich,
    file,
    message,
    title,
    split: (thread: boolean) => splitMessages(parsed, thread ? bodyStart : 0, limit, bytes),
  };
}

export type LongMessage = NonNullable<ReturnType<typeof longMessage>>;
