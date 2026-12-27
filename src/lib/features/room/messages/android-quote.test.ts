// @vitest-environment happy-dom

import { afterEach, expect, test, vi } from 'vitest';
import { androidQuoteMenu } from './android-quote';
import { selectedQuote } from '../timeline/timeline-item-selection';

vi.mock(import('#lib/platform/os.js'), async (importOriginal) => ({
  ...(await importOriginal()),
  isAndroid: () => true,
}));

afterEach(() => {
  getSelection()?.removeAllRanges();
  delete window.__sableQuoteSelection;
  document.body.replaceChildren();
});

test('native actions follow the adjusted selection and leave unrelated text alone', () => {
  const body = document.createElement('article');
  const text = document.createTextNode('first second');
  body.append(text);
  document.body.append(body);
  const replies: string[] = [];
  const markdown: string[] = [];
  const detach = androidQuoteMenu(body, () => {
    const quote = selectedQuote(body, { rendered: false });
    if (!quote) return null;
    return {
      onQuoteReply: () => replies.push(quote.text),
      onQuoteMarkdown: () => markdown.push(quote.text),
    };
  });
  const select = (start: number, end: number) => {
    const range = document.createRange();
    range.setStart(text, start);
    range.setEnd(text, end);
    getSelection()?.removeAllRanges();
    getSelection()?.addRange(range);
  };
  expect(window.__sableQuoteSelection?.()).toBeUndefined();
  select(0, 5);
  expect(window.__sableQuoteSelection?.()).toEqual(['Reply', 'MD quote']);
  select(6, 12);
  window.__sableQuoteSelection?.('reply');
  expect(replies).toEqual(['second']);
  expect(getSelection()?.isCollapsed).toBe(true);
  select(0, 5);
  window.__sableQuoteSelection?.('markdown');
  expect(markdown).toEqual(['first']);
  detach?.();
  select(0, 5);
  expect(window.__sableQuoteSelection?.()).toBeUndefined();
});
