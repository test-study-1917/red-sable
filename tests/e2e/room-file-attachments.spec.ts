import { readFile } from 'node:fs/promises';

import en from '../../src/locales/en.json' with { type: 'json' };
import { expect, test, SIGNED_OUT } from './fixtures/test';
import { timelineItem } from './fixtures/timeline-items';

test.use({ storageState: SIGNED_OUT, hasTouch: true, viewport: { width: 320, height: 700 } });

test('mobile: file rows download and jump without opening the viewer', async ({
  app,
  page,
  installRoomCore,
}, testInfo) => {
  const filename = '会议资料—城市文化与公共空间研究讨论稿（第十二次修订）.txt';
  const eventId = '$general-8:example.test';
  const source = 'mxc://example.test/meeting-notes';
  const text = 'Original meeting notes';
  await page.addInitScript(
    ({ eventId, filename, source, text }) => {
      window.__e2eRoomAttachments = [
        {
          event_id: eventId,
          gallery_index: null,
          sender: '@alice:example.test',
          timestamp: 1_700_000_000_000,
          content: { kind: 'file', filename, source, mime: 'text/plain', size: text.length },
        },
      ];
      window.__e2eFetchMedia = (requestedSource, width, height) => {
        if (requestedSource !== source || width !== 0 || height !== 0) {
          throw new Error('Expected the original attachment');
        }
        return Promise.resolve(new TextEncoder().encode(text));
      };
    },
    { eventId, filename, source, text }
  );
  await installRoomCore('ready');
  await app.openRoom('!room:example.test');

  await page
    .locator('.room-header')
    .getByRole('button', { name: /^General/ })
    .click();
  const panel = page.getByRole('dialog', { name: 'General', exact: true });
  await panel.getByRole('tab', { name: en.room.detailsFilesTitle }).click();
  const row = panel.getByRole('listitem').filter({ hasText: filename });
  const download = row.getByRole('button', { name: `${en.common.download}: ${filename}` });
  const jump = row.getByRole('button', { name: `${en.common.jumpToMessage}: ${filename}` });
  await expect(download).toBeInViewport();
  await expect(jump).toBeInViewport();
  const fileButtons = row.getByRole('button');
  await expect(fileButtons).toHaveCount(3);
  for (const button of await fileButtons.all()) {
    await expect(button).toHaveCSS('scroll-margin-block-start', '48px');
  }
  const downloadBox = await download.boundingBox();
  const jumpBox = await jump.boundingBox();
  if (!downloadBox || !jumpBox) throw new Error('Both file shortcuts must have bounds');
  expect(downloadBox.width).toBeGreaterThanOrEqual(48);
  expect(jumpBox.width).toBeGreaterThanOrEqual(48);
  expect(downloadBox.x + downloadBox.width).toBeLessThanOrEqual(jumpBox.x);
  expect(jumpBox.x + jumpBox.width).toBeLessThanOrEqual(320);
  await panel.screenshot({ path: testInfo.outputPath('file-attachments-mobile.png') });

  const downloaded = page.waitForEvent('download');
  await download.tap();
  const file = await downloaded;
  expect(file.suggestedFilename()).toBe(filename);
  expect(await readFile(await file.path(), 'utf8')).toBe(text);
  await expect(page.getByRole('dialog', { name: en.viewer.title })).toHaveCount(0);
  await expect(panel).toBeVisible();

  await jump.tap();
  await expect(panel).toHaveCount(0);
  await expect(page).toHaveURL((url) => url.searchParams.get('event') === eventId);
  await expect(page.locator('.highlighted')).toContainText('General message 8');
});

test('mobile: holding a video tile shows its filename without fetching media', async ({
  app,
  browserName,
  core,
  page,
  installRoomCore,
}) => {
  test.skip(browserName !== 'chromium', 'Uses Chromium touch input');
  const filename = 'Project walkthrough.mp4';
  await page.addInitScript((filename) => {
    window.__e2eRoomAttachments = [
      {
        event_id: '$general-8:example.test',
        gallery_index: null,
        sender: '@alice:example.test',
        timestamp: 1_700_000_000_000,
        content: {
          kind: 'video',
          filename,
          source: 'mxc://example.test/walkthrough',
          mime: 'video/mp4',
          width: 1280,
          height: 720,
          blurhash: null,
          thumbnail: 'mxc://example.test/walkthrough-thumbnail',
          spoiler: null,
        },
      },
    ];
  }, filename);
  await installRoomCore('ready');
  await app.openRoom('!room:example.test');
  await page
    .locator('.room-header')
    .getByRole('button', { name: /^General/ })
    .click();
  const panel = page.getByRole('dialog', { name: 'General', exact: true });
  await panel.getByRole('tab', { name: en.room.detailsMediaTitle }).click();
  const tile = panel.getByRole('button', { name: /Project walkthrough/ });
  await expect(tile).toBeInViewport();
  const box = await tile.boundingBox();
  if (!box) throw new Error('Expected the video tile to have bounds');

  const touch = await page.context().newCDPSession(page);
  await touch.send('Input.dispatchTouchEvent', {
    type: 'touchStart',
    touchPoints: [{ x: box.x + box.width / 2, y: box.y + box.height / 2 }],
  });
  const toast = page.locator('.toast-region').getByText(filename, { exact: true });
  await expect(toast).toBeVisible();
  await touch.send('Input.dispatchTouchEvent', { type: 'touchEnd', touchPoints: [] });
  const viewer = page.getByRole('dialog', { name: en.viewer.title });
  await expect(viewer).toHaveCount(0);
  expect((await core.commands()).filter((command) => command.startsWith('fetch_media'))).toEqual(
    []
  );

  await tile.tap();
  await expect(viewer).toBeVisible();
  await expect.poll(() => core.commands()).toContain('fetch_media 0x0');
});

test.describe('desktop file reader', () => {
  test.use({ hasTouch: false, isMobile: false, viewport: { width: 1280, height: 800 } });

  test('opens a DOCX from the file sidebar with its document structure and image', async ({
    app,
    page,
    installRoomCore,
  }) => {
    const filename = 'Project notes.docx';
    const bytes = [...(await readFile(new URL('./fixtures/reader.docx', import.meta.url)))];
    await page.addInitScript(
      ({ bytes, filename }) => {
        window.__e2eRoomAttachments = [
          {
            event_id: '$general-8:example.test',
            gallery_index: null,
            sender: '@alice:example.test',
            timestamp: 1_700_000_000_000,
            content: {
              kind: 'file',
              filename,
              mime: 'application/octet-stream',
              size: bytes.length,
              source: 'mxc://example.test/project-notes',
            },
          },
        ];
        window.__e2eFetchMedia = () => Promise.resolve(Uint8Array.from(bytes));
      },
      { bytes, filename }
    );
    await installRoomCore('ready');
    await app.openRoom('!room:example.test');
    await page.getByRole('button', { name: en.timeline.attachmentsTitle, exact: true }).click();
    await page.getByRole('tab', { name: en.timeline.attachmentsFiles, exact: true }).click();
    await page.getByRole('button', { name: /^Project notes\.docx, shared by / }).click();

    const reader = page.getByRole('complementary', { name: filename });
    await expect(reader.getByRole('heading', { name: 'Project notes', exact: true })).toBeVisible();
    await expect(reader.getByText('Meeting summary')).toBeVisible();
    await expect(reader.getByRole('listitem')).toHaveText('Review budget');
    await expect(reader.getByRole('cell', { name: 'Approved' })).toBeVisible();
    const image = reader.getByRole('img', { name: 'Budget swatch' });
    await expect(image).toBeVisible();
    await expect(image).toHaveJSProperty('naturalWidth', 2);
  });

  test('opens a timeline DOCX and resumes reading when switching rooms', async ({
    app,
    core,
    page,
    installRoomCore,
  }) => {
    const filename = 'Project notes.docx';
    const bytes = [...(await readFile(new URL('./fixtures/reader.docx', import.meta.url)))];
    await page.addInitScript((bytes) => {
      window.__e2eFetchMedia = () => Promise.resolve(Uint8Array.from(bytes));
    }, bytes);
    await installRoomCore('ready');
    await app.openRoom('!room:example.test');
    const item = timelineItem('general-19', filename);
    await core.setTimelineItemById(await core.subscription(), item.id, {
      ...item,
      content: {
        kind: 'file',
        filename,
        mime: 'application/octet-stream',
        size: bytes.length,
        source: 'mxc://example.test/project-notes',
        caption: null,
        html: null,
        external_url: null,
      },
    });
    await page.getByRole('button', { name: en.reader.open, exact: true }).click();
    const reader = page.getByRole('complementary', { name: filename });
    const viewport = reader.getByRole('region', { name: filename });
    await expect(viewport.getByText('Meeting summary')).toBeVisible();
    const context = page.context();
    await context.route('https://example.test/project', (route) =>
      route.fulfill({ body: 'Project' })
    );
    const opened = context.waitForEvent('page');
    await viewport.getByRole('link', { name: 'Project website' }).click();
    const tab = await opened;
    await expect(tab).toHaveURL('https://example.test/project');
    await tab.close();

    await viewport.evaluate((node) => (node.scrollTop = 500));
    await expect.poll(() => viewport.evaluate((node) => node.scrollTop)).toBe(500);
    const resume = page.getByRole('button', { name: `Resume reading ${filename}` });
    await app.openRoomFromList('Random');
    await expect(reader).toBeHidden();
    await expect(resume).toBeVisible();
    await resume.click();
    await expect.poll(() => viewport.evaluate((node) => node.scrollTop)).toBeCloseTo(500, 0);
    await app.openRoomFromList('General');
    await expect(resume).toBeHidden();
    await expect.poll(() => viewport.evaluate((node) => node.scrollTop)).toBeCloseTo(500, 0);
    await app.openRoomFromList('Random');
    await expect(resume).toBeVisible();
    await app.openRoomFromList('General');
    await expect.poll(() => viewport.evaluate((node) => node.scrollTop)).toBeCloseTo(500, 0);

    await app.openRoomFromList('Random');
    await resume.click();
    await reader.getByRole('button', { name: en.timeline.moreActions }).click();
    await reader.getByRole('button', { name: en.common.jumpToMessage }).click();
    await expect(page).toHaveURL((url) => url.searchParams.get('event') === item.event_id);
    expect(app.currentRoomId()).toBe('!room:example.test');
  });

  test('opens a timeline PDF in the desktop reader and restores the current page', async ({
    app,
    core,
    page,
    installRoomCore,
  }) => {
    await page.addInitScript(() => {
      const pdf = [
        '%PDF-1.1',
        '1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj',
        '2 0 obj<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>endobj',
        '3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj',
        '4 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 220 220]>>endobj',
        'trailer<</Root 1 0 R>>',
        '%%EOF',
      ].join('\n');
      window.__e2eFetchMedia = () => Promise.resolve(new TextEncoder().encode(pdf));
    });
    await installRoomCore('ready');
    await app.openRoom('!room:example.test');
    const filename = 'report.pdf';
    const item = timelineItem('general-19', filename);
    await core.setTimelineItemById(await core.subscription(), item.id, {
      ...item,
      content: {
        kind: 'file',
        filename,
        mime: 'application/pdf',
        size: null,
        source: 'mxc://example.test/report.pdf',
        caption: null,
        html: null,
        external_url: null,
      },
    });
    await page.getByRole('button', { name: en.reader.open, exact: true }).click();
    const reader = page.getByRole('complementary', { name: filename });
    await expect(reader.getByRole('img', { name: 'report.pdf, page 1 of 2' })).toBeVisible();
    await reader.getByRole('button', { name: en.pdf.nextPage }).click();
    await app.openRoomFromList('Random');
    await expect(reader).toBeHidden();
    await page.getByRole('button', { name: `Resume reading ${filename}` }).click();
    await expect(reader.getByRole('img', { name: 'report.pdf, page 2 of 2' })).toBeVisible();
  });

  test('opens a web link from a desktop timeline message', async ({
    app,
    core,
    page,
    installRoomCore,
  }) => {
    await installRoomCore('ready');
    await app.openRoom('!room:example.test');
    const url = 'https://example.test/reference';
    await core.setTimelineItemById(
      await core.subscription(),
      'general-19',
      timelineItem('general-19', `<a href="${url}">Reference site</a>`)
    );
    const context = page.context();
    await context.route(url, (route) => route.fulfill({ body: 'Reference' }));
    const opened = context.waitForEvent('page');
    await page.getByRole('link', { name: 'Reference site' }).click();
    await expect(await opened).toHaveURL(url);
  });

  test('opens webpage and message links from Markdown in the desktop reader', async ({
    app,
    core,
    page,
    installRoomCore,
  }) => {
    const url = 'https://example.test/markdown-reference';
    const filename = 'Reading notes.md';
    const messageId = '$general-8:example.test';
    const messageUrl = `https://matrix.to/#/!room%3Aexample.test/${encodeURIComponent(messageId)}`;
    const bareUrl = 'https://example.org/guide';
    const codeUrl = 'https://example.org/in-code';
    await page.addInitScript(
      (text) => {
        window.__e2eFetchMedia = () => Promise.resolve(new TextEncoder().encode(text));
      },
      [
        '# Reading notes',
        `[Reference site](${url})`,
        bareUrl,
        '`' + codeUrl + '`',
        `[Original message](${messageUrl})`,
      ].join('\n\n')
    );
    await installRoomCore('ready');
    await app.openRoom('!room:example.test');
    const item = timelineItem('general-19', filename);
    await core.setTimelineItemById(await core.subscription(), item.id, {
      ...item,
      content: {
        kind: 'file',
        filename,
        mime: 'text/markdown',
        size: null,
        source: 'mxc://example.test/reading-notes',
        caption: null,
        html: null,
        external_url: null,
      },
    });
    await page.getByRole('button', { name: filename, exact: true }).click();
    const reader = page.getByRole('complementary', { name: filename });
    await expect(reader.getByText(codeUrl, { exact: true })).toBeVisible();
    await expect(reader.getByRole('link', { name: codeUrl, exact: true })).toHaveCount(0);
    const context = page.context();
    for (const [label, destination] of [
      ['Reference site', url],
      [bareUrl, bareUrl],
    ]) {
      await context.route(destination, (route) => route.fulfill({ body: 'Reference' }));
      const link = reader.getByRole('link', { name: label, exact: true });
      await link.hover();
      const opened = context.waitForEvent('page');
      await link.click();
      const tab = await opened;
      await expect(tab).toHaveURL(destination);
      await tab.close();
    }
    await reader.getByRole('link', { name: 'Original message', exact: true }).click();
    await expect(page).toHaveURL((url) => url.searchParams.get('event') === messageId);
    await expect(page.locator('.highlighted')).toContainText('General message 8');
  });
});
