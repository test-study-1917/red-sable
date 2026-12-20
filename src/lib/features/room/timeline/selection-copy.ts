import { quoteDocument } from '../messages/selected-quote';

function selectedBody(range: Range, body: Element): string {
  const part = document.createRange();
  part.selectNodeContents(body);
  if (range.compareBoundaryPoints(Range.START_TO_START, part) > 0) {
    part.setStart(range.startContainer, range.startOffset);
  }
  if (range.compareBoundaryPoints(Range.END_TO_END, part) < 0) {
    part.setEnd(range.endContainer, range.endOffset);
  }

  const fragment = part.cloneContents();
  for (const control of fragment.querySelectorAll(
    '[hidden], [aria-hidden="true"], .screen-reader-only'
  )) {
    control.remove();
  }
  for (const image of fragment.querySelectorAll<HTMLImageElement>('img[data-mx-emoticon]')) {
    const label = (image.dataset.shortcode || image.alt || image.title).replace(/^:|:$/g, '');
    if (label) image.alt = `:${label}:`;
  }
  return quoteDocument(fragment).body.trim();
}

/** Leave native copy alone unless at least two message bodies contribute text. */
export function selectionCopyText(
  selection: Selection | null,
  timeline: Element,
  formatTime: (timestamp: number) => string
): string | null {
  if (!selection || selection.rangeCount !== 1 || selection.isCollapsed) return null;
  const range = selection.getRangeAt(0);
  if (!timeline.contains(range.commonAncestorContainer)) return null;
  const messages = timeline.querySelectorAll<HTMLElement>('article[data-copy-sender]');
  const lines: string[] = [];
  let previous: DOMStringMap | undefined;
  let copied = 0;
  for (const message of messages) {
    if (!range.intersectsNode(message)) continue;
    const body = message.querySelector('[data-copy-body] > .formatted-body');
    if (!body || !range.intersectsNode(body)) continue;
    const text = selectedBody(range, body);
    if (!text) continue;

    const sender = message.dataset;
    if (
      !sender.copySenderId ||
      sender.copySenderId !== previous?.copySenderId ||
      sender.copySender !== previous.copySender ||
      sender.copyPersona !== previous.copyPersona
    ) {
      if (previous) lines.push('');
      lines.push(`${sender.copySender}, ${formatTime(Number(sender.copyTime))}`);
    }
    lines.push(text);
    previous = sender;
    copied += 1;
  }
  return copied > 1 ? lines.join('\n') : null;
}
