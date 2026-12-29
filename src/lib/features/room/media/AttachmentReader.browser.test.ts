import { expect, test, vi, afterEach } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';
import type { ComponentProps } from 'svelte';

vi.mock('$app/state', () => import('#lib/test-support/app-state.js'));
vi.mock('$app/navigation', () => import('#lib/test-support/app-navigation.js'));
vi.mock('#lib/core/context.js', async () => {
  const mock = await import('#lib/core/__mocks__/context.js');
  return { useCoreClient: () => mock.core };
});
vi.mock('#lib/platform/overlay-back.svelte.js', () => ({
  holdOverlayBack: () => {},
  afterOverlayPops: () => Promise.resolve(),
}));
vi.mock('#lib/rooms/room-list.svelte.js', async (importOriginal) => ({
  ...(await importOriginal<typeof import('#lib/rooms/room-list.svelte.js')>()),
  useRoomList: () => ({ rooms: [], roomSpaces: () => null }),
}));

import { core } from '#lib/core/__mocks__/context.js';
import { setLanguage } from '#lib/i18n.js';
import { removeLocalValue } from '#lib/platform/local-json.js';
import { OpenRoomSearch } from '../room-panels.svelte';
import AttachmentReaderHarness from './AttachmentReaderHarness.test.svelte';

afterEach(() => {
  core.fetchMedia.mockReset();
  removeLocalValue('sable-document-settings');
});

async function openFile(
  filename: string,
  content: string,
  props: Partial<ComponentProps<typeof AttachmentReaderHarness>> = {}
) {
  await setLanguage('en');
  core.fetchMedia.mockResolvedValue(new TextEncoder().encode(content));
  const reader = {
    canPost: true,
    canForward: () => true,
    copyLink: vi.fn(),
    forward: vi.fn(),
    insertQuote: vi.fn(),
    reply: vi.fn(),
    open: vi.fn(),
    find: new OpenRoomSearch(),
  };
  const onClose = vi.fn();
  const onJump = vi.fn();
  const screen = await render(AttachmentReaderHarness, {
    reader,
    onJump,
    onClose,
    roomId: '!news:example.org',
    eventId: '$' + filename,
    file: { source: 'mxc://example.org/' + filename, filename, mime: 'text/plain', size: null },
    ...props,
  });
  if (!filename.endsWith('.pdf'))
    await expect.element(page.getByRole('region', { name: filename })).toBeVisible();
  return { screen, reader, onJump, onClose };
}

const button = (name: string) => page.getByRole('button', { name, exact: true });

test.each(['', '# Reading notes\n\n'])('links a bare web address after %j', async (prefix) => {
  const url = 'https://example.org/guide';
  await openFile('address.md', prefix + url);
  await expect.element(page.getByRole('link', { name: url })).toHaveAttribute('href', url);
});

test('rendered Markdown, source mode, reading settings and jumping to the original event', async () => {
  await page.viewport(1200, 800);
  const { onJump, reader } = await openFile('news.md', '# Daily News\n\n**Hello** world');
  await expect.element(page.getByText('Hello', { exact: true })).toBeVisible();
  expect(document.querySelector('.document strong')?.textContent).toBe('Hello');
  await button('More actions').click();
  await button('View Markdown source').click();
  expect(document.querySelector('.document pre')?.textContent).toContain('**Hello**');
  await button('More actions').click();
  await button('Reading settings').click();
  await button('Increase text size').click();
  expect(document.querySelector<HTMLElement>('.document')?.style.fontSize).toBe('17px');
  await userEvent.keyboard('{Escape}');
  await button('Copy message link').click();
  expect(reader.copyLink).toHaveBeenCalledWith('$news.md', '!news:example.org');
  await button('More actions').click();
  await button('Jump to message').click();
  expect(onJump).toHaveBeenCalledWith('$news.md');
});

test('room search focuses a document search spanning Markdown nodes and Escape closes it first', async () => {
  const { reader, onClose } = await openFile('search.md', '**Hello** world!\n\nHello world.');
  expect(reader.find.run()).toBe(true);
  const field = page.getByRole('searchbox');
  await expect.element(field).toHaveFocus();
  await field.fill('hello world');
  await expect.element(page.getByText('1/2')).toBeVisible();
  expect(CSS.highlights.get('reader-current')?.size).toBe(1);
  await userEvent.keyboard('{Enter}');
  await expect.element(page.getByText('2/2')).toBeVisible();
  await button('Previous match').click();
  await expect.element(page.getByText('1/2')).toBeVisible();
  await userEvent.keyboard('{Escape}');
  expect(onClose).not.toHaveBeenCalled();
  await expect.element(field).not.toBeInTheDocument();
  expect(CSS.highlights.has('reader-current')).toBe(false);
  await userEvent.keyboard('{Escape}');
  expect(onClose).toHaveBeenCalledOnce();
});

test('export hits restore the requested source offset even with a UTF-8 BOM and CRLF', async () => {
  const text = '\uFEFF新闻 **重点**\r\n' + '文档正文\r\n'.repeat(150) + '📌重点';
  await openFile('match.md', text, {
    embedded: true,
    mode: 'source',
    query: '重点',
    start: text.replaceAll('\r', '').lastIndexOf('重点') - 1,
  });
  await expect.element(page.getByText('2/2')).toBeVisible();
  expect(document.querySelector('.viewport')?.scrollTop).toBeGreaterThan(0);
  expect(document.querySelector('.document')?.textContent).toContain('**重点**');
});

test('the mobile reader fits a narrow viewport and places search inside the drawer', async () => {
  await page.viewport(390, 844);
  await openFile('phone.txt', '键盘'.repeat(1000), { modal: true });
  await button('More actions').click();
  await button('Find in document').click();
  const field = page.getByRole('searchbox');
  await field.fill('键盘');
  await expect.element(page.getByText('1/1000')).toBeVisible();
  const viewport = page.getByRole('region', { name: 'phone.txt' }).element();
  expect(viewport.scrollWidth).toBe(viewport.clientWidth);
  expect(viewport.getBoundingClientRect().right).toBeLessThanOrEqual(390);
});

test.each(['Quote as Markdown', 'Reply to selection'])(
  'a desktop drag opens %s without a context click',
  async (item) => {
    await page.viewport(1200, 800);
    const { reader } = await openFile('quotes.md', 'Read **news** online');
    const strong = page.getByText('news', { exact: true }).element();
    strong.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerType: 'mouse' }));
    getSelection()?.selectAllChildren(strong);
    strong.dispatchEvent(
      new PointerEvent('pointerup', { bubbles: true, pointerType: 'mouse', button: 0 })
    );
    await page.getByRole('menuitem', { name: item }).click();
    if (item === 'Quote as Markdown') {
      expect(reader.insertQuote).toHaveBeenCalledWith('news');
      expect(reader.reply).not.toHaveBeenCalled();
      return;
    }
    expect(reader.reply).toHaveBeenCalledWith(
      '$quotes.md',
      expect.objectContaining({
        text: 'news',
        attachment: { rendered: true, offset: 5, gallery_index: null },
      })
    );
    expect(reader.insertQuote).not.toHaveBeenCalled();
  }
);

test('a quote jumps to the selected occurrence of the same sentence in a long attachment', async () => {
  const paragraph = '最新报道\n';
  await openFile('quoted.txt', paragraph.repeat(180), {
    quote: {
      text: '最新报道',
      body: '最新报道',
      start: 0,
      end: 4,
      attachment: { offset: paragraph.length * 160, rendered: false, gallery_index: null },
    },
  });
  await expect
    .poll(() => document.querySelector('.quoted-passage-highlight')?.textContent)
    .toBe('最新报道');
  const mark = document.querySelector('.quoted-passage-highlight');
  expect(mark?.previousSibling?.textContent?.length).toBe(paragraph.length * 160);
  expect(document.querySelector('.viewport')?.scrollTop).toBeGreaterThan(0);
});

test('reopening the same file restores the saved reading position', async () => {
  const contents = '第一段，新闻简报。\n'.repeat(120);
  const { screen } = await openFile('progress.txt', contents);
  const frame = page.getByRole('region').element();
  await new Promise(requestAnimationFrame);
  frame.scrollTop = 950;
  await expect
    .poll(() => document.querySelector<HTMLElement>('.progress')?.style.transform)
    .not.toBe('scaleX(0)');
  await screen.unmount();
  await openFile('progress.txt', contents);
  await expect.poll(() => page.getByRole('region').element().scrollTop).toBeCloseTo(950, 0);
});

test('the PDF controls change the rendered page, zoom, and remember the current page', async () => {
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 250 200] >>',
  ];
  let pdf = '%PDF-1.4\n';
  const offsets = objects.map((object, index) => {
    const offset = pdf.length;
    pdf += `${String(index + 1)} 0 obj\n${object}\nendobj\n`;
    return offset;
  });
  const xref = pdf.length;
  pdf += 'xref\n0 5\n0000000000 65535 f \n';
  for (const offset of offsets) pdf += `${String(offset).padStart(10, '0')} 00000 n \n`;
  pdf += `trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n${String(xref)}\n%%EOF`;
  const file = {
    source: 'mxc://example.org/report',
    filename: 'report.pdf',
    mime: 'application/pdf',
    size: pdf.length,
  };
  const { screen } = await openFile(file.filename, pdf, { file });
  const pageTwo = page.getByRole('img', { name: 'report.pdf, page 2 of 2' });
  await button('Next page').click();
  await expect.element(pageTwo).toBeVisible();
  await button('Zoom in').click();
  await expect.element(page.getByText('125%')).toBeVisible();
  await screen.unmount();
  await openFile(file.filename, pdf, { file });
  await expect.element(pageTwo).toBeVisible();
});
