// @vitest-environment happy-dom

import { expect, test } from 'vitest';
import { longMessage, messageBudget, messageBytes } from './long-message';
import { richFromPlain, serializeComposer, serializePlain, textDoc } from './editor/serialize';

test('a plain message can fit while the same amount of formatted Chinese text needs splitting', () => {
  const text = '闻'.repeat(11_000);
  const plain = textDoc(text);
  const budget = messageBudget(false);
  expect(longMessage(plain, false, serializePlain(plain), budget)).toBeNull();
  const rich = richFromPlain(textDoc('**' + text + '**'));
  const article = longMessage(rich, true, serializeComposer(rich), budget);
  const parts = article?.split(false) ?? [];
  expect(parts).toHaveLength(2);
  expect(parts.map((part) => part.body.replaceAll('**', '')).join('')).toBe(text);
  expect(parts.every((part) => part.formatted?.includes('<strong>'))).toBe(true);
  expect(parts.every((part) => messageBytes(part) <= budget)).toBe(true);
});

test.each(['\n', '\n\n'])(
  'thread title is removed only from the thread body, preserving the Markdown file (%j)',
  async (separator) => {
    const source = '# 每日新闻' + separator + '事件与后续报道。'.repeat(1000);
    const doc = textDoc(source);
    const article = longMessage(doc, false, serializePlain(doc), 1024);
    if (!article) throw new Error('missing article');
    expect(article.title).toBe('每日新闻');
    expect(article.file.name).toBe('每日新闻.md');
    expect(article.file.type).toBe('text/markdown');
    expect(await article.file.text()).toBe(source);
    expect(article.split(false)[0].body).toContain('每日新闻');
    expect(
      article
        .split(true)
        .map((part) => part.body)
        .join('')
    ).toBe('事件与后续报道。'.repeat(1000));
  }
);

test('splits at a paragraph boundary and keeps an untitled body and emoji intact', () => {
  const emoji = '👩🏽‍🎨';
  const first = emoji.repeat(100);
  const doc = textDoc(first + '\n\n' + first.repeat(3));
  const article = longMessage(doc, true, serializeComposer(doc), 1700);
  if (!article) throw new Error('missing article');
  expect(article.title).toBe('');
  const parts = article.split(true);
  expect(parts[0].body).toBe(first);
  expect(parts.every((part) => !part.body.replaceAll(emoji, ''))).toBe(true);
  expect(parts.map((part) => part.body).join('')).toBe(first.repeat(4));
});

test('the entire UTF-8 payload counts towards the limit, including a selected quote', () => {
  const quote = { body: '正文'.repeat(5000), start: 0, end: 2, text: '正文', attachment: null };
  expect(messageBudget(false, quote)).toBeLessThan(messageBudget(false) - 30000);
  expect(messageBudget(true)).toBeLessThan(messageBudget(false));
});
