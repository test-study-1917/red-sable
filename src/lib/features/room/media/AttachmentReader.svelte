<script lang="ts">
  import { tick, untrack } from 'svelte';
  import { on } from 'svelte/events';
  import CaretLeftIcon from 'phosphor-svelte/lib/CaretLeftIcon';
  import CaretRightIcon from 'phosphor-svelte/lib/CaretRightIcon';
  import ChatCenteredTextIcon from 'phosphor-svelte/lib/ChatCenteredTextIcon';
  import CodeIcon from 'phosphor-svelte/lib/CodeIcon';
  import CopyIcon from 'phosphor-svelte/lib/CopyIcon';
  import DotsThreeVerticalIcon from 'phosphor-svelte/lib/DotsThreeVerticalIcon';
  import DownloadSimpleIcon from 'phosphor-svelte/lib/DownloadSimpleIcon';
  import LinkIcon from 'phosphor-svelte/lib/LinkIcon';
  import MagnifyingGlassIcon from 'phosphor-svelte/lib/MagnifyingGlassIcon';
  import MinusIcon from 'phosphor-svelte/lib/MinusIcon';
  import PlusIcon from 'phosphor-svelte/lib/PlusIcon';
  import ShareFatIcon from 'phosphor-svelte/lib/ShareFatIcon';
  import TextAaIcon from 'phosphor-svelte/lib/TextAaIcon';
  import XIcon from 'phosphor-svelte/lib/XIcon';

  import { useCoreClient } from '#lib/core/context.js';
  import { i18n } from '#lib/i18n.js';
  import { markdownToContent, topicToHtml } from '#lib/model/model.js';
  import { readJson, readText, writeJson, writeText } from '#lib/platform/local-json.js';
  import { matrixLinkHost } from '#lib/rooms/matrix-link.js';
  import { splitCodeLines } from '#lib/ui/code-lines.js';
  import { Copied } from '#lib/ui/copied.svelte.js';
  import { isDocxAttachment } from '#lib/ui/docx-attachment.js';
  import { downloadUrl } from '#lib/ui/download.js';
  import { MediaViewerResource } from '#lib/ui/media/media-viewer-resource.svelte.js';
  import { isPdfAttachment } from '#lib/ui/pdf-attachment.js';
  import PdfViewer from '#lib/ui/PdfViewer.svelte';
  import PanelHeader from '#lib/ui/primitives/PanelHeader.svelte';
  import PanelHeaderButton from '#lib/ui/primitives/PanelHeaderButton.svelte';
  import Spinner from '#lib/ui/primitives/Spinner.svelte';
  import '#lib/ui/primitives/menu.css';
  import { textAttachmentLanguage } from '#lib/ui/text-attachment.js';
  import FormattedBody from '../messages/FormattedBody.svelte';
  import RoomSidePanel from '../RoomSidePanel.svelte';
  import {
    getAttachmentReader,
    provideAttachmentReader,
    type OpenDocument,
  } from './attachment-reader';
  import AttachmentSelection from './AttachmentSelection.svelte';
  import DocumentFind from './DocumentFind.svelte';
  import { afterClosing } from './room-attachments';

  interface Props extends OpenDocument {
    roomId: string;
    query?: string;
    start?: number;
    modal?: boolean;
    embedded?: boolean;
    canCompose?: boolean;
    onJump: (eventId: string) => void;
    onClose: () => void;
    onCompose?: () => void;
  }

  let {
    roomId,
    eventId,
    galleryIndex,
    file,
    mode: initialMode,
    quote,
    query = '',
    start,
    modal = false,
    embedded = false,
    canCompose = true,
    onJump,
    onClose,
    onCompose,
  }: Props = $props();

  const core = useCoreClient();
  const resource = new MediaViewerResource(core);
  const reader = getAttachmentReader();
  const copied = new Copied();

  // The history dialog must relinquish focus before the room composer can accept input.
  if (reader && untrack(() => embedded)) {
    provideAttachmentReader({
      ...reader,
      get canPost() {
        return reader.canPost;
      },
      reply: (id, selected) => {
        onCompose?.();
        reader.reply(id, selected);
      },
      insertQuote: (text) => {
        onCompose?.();
        reader.insertQuote(text);
      },
    });
  }

  const defaults = { size: 16, spacing: 1.6, font: 'inherit', wrap: true, lines: false };
  const settingsKey = 'sable-document-settings';
  let settings = $state(
    readJson(
      settingsKey,
      (value) => {
        const stored = value as typeof defaults;
        return {
          size:
            Number.isInteger(stored.size) && stored.size >= 12 && stored.size <= 32
              ? stored.size
              : defaults.size,
          spacing: [1.25, 1.6, 2].includes(stored.spacing) ? stored.spacing : defaults.spacing,
          font: ['inherit', 'serif', 'monospace'].includes(stored.font)
            ? stored.font
            : defaults.font,
          wrap: stored.wrap !== false,
          lines: stored.lines === true,
        };
      },
      { ...defaults }
    )
  );
  $effect(() => writeJson(settingsKey, settings));
  let pdf = $derived(isPdfAttachment(file.mime, file.filename));
  let docx = $derived(!pdf && isDocxAttachment(file.mime, file.filename));
  let markdown = $derived(
    !docx &&
      (textAttachmentLanguage(file.mime, file.filename) === 'markdown' ||
        /\.markdown$/i.test(file.filename) ||
        /^text\/x-markdown\b/i.test(file.mime ?? ''))
  );
  let mode = $derived(docx || markdown ? (initialMode ?? 'rendered') : 'source');
  let text = $state<string | null>(null);
  let docxHtml = $state<string | null>(null);
  let failed = $state(false);
  let html = $derived(mode === 'rendered' && text ? renderMarkdown(text) : null);
  let numbered = $derived(mode === 'source' && settings.lines);
  let body = $state<HTMLElement>();
  let viewport = $state<HTMLElement>();
  let find = $state<ReturnType<typeof DocumentFind>>();
  let finding = $derived(query !== '');
  let menu = $state<'actions' | 'settings' | null>(null);
  let menuAnchor = $state<HTMLElement>();
  let progress = $state(0);
  let page = $state(1);
  let pages = $state(0);
  let zoom = $state(1);
  let positionKey = $derived(
    `sable-document:${core.session?.account_id ?? ''}:${roomId}:${eventId}:${galleryIndex ?? ''}:${mode}`
  );

  function renderMarkdown(source: string): string | null {
    const formatted = markdownToContent(source, [], matrixLinkHost()).formatted_body;
    const webAddress = /https?:\/\/|www\./i;
    if (!webAddress.test(source)) return formatted;
    if (formatted === null) {
      const withLinks = topicToHtml(source);
      return withLinks.includes('<a ') ? withLinks : null;
    }
    const template = document.createElement('template');
    template.innerHTML = formatted;
    const walker = document.createTreeWalker(template.content, NodeFilter.SHOW_TEXT);
    const textNodes: Text[] = [];
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (
        node instanceof Text &&
        webAddress.test(node.data) &&
        !node.parentElement?.closest('a, code, pre, [data-mx-maths]')
      ) {
        textNodes.push(node);
      }
    }
    const links = document.createElement('template');
    for (const node of textNodes) {
      links.innerHTML = topicToHtml(node.data);
      if (links.content.querySelector('a')) node.replaceWith(links.content);
    }
    return template.innerHTML;
  }

  $effect(() => resource.load(file.source, file.mime));
  $effect(() => {
    const url = resource.url;
    const renderWordDocument = docx;
    text = null;
    docxHtml = null;
    failed = false;
    if (pdf || !url) return;
    let active = true;
    void fetch(url)
      .then(async (response) => {
        if (!renderWordDocument) return response.text();
        const [{ renderDocx }, bytes] = await Promise.all([
          import('./docx-preview.js'),
          response.arrayBuffer(),
        ]);
        return renderDocx(bytes);
      })
      .then((source) => {
        if (!active) return;
        if (renderWordDocument) {
          docxHtml = source;
          return;
        }
        text = source.replaceAll('\r\n', '\n');
      })
      .catch(() => {
        if (active) failed = true;
      });
    return () => {
      active = false;
    };
  });

  $effect(() => {
    const frame = viewport;
    const content = body;
    if (!frame || !content) return;
    const key = positionKey;
    const restore = !quote && !query;
    const update = () => {
      const extent = frame.scrollHeight - frame.clientHeight;
      progress = extent > 0 ? frame.scrollTop / extent : 1;
    };
    const initial = requestAnimationFrame(() => {
      if (!finding && !embedded && !menu) frame.focus({ preventScroll: true });
      if (restore)
        frame.scrollTop = Number(readText(key)) * (frame.scrollHeight - frame.clientHeight);
      update();
    });
    const resize = new ResizeObserver(update);
    resize.observe(frame);
    resize.observe(content);
    const off = on(frame, 'scroll', update);
    return () => {
      cancelAnimationFrame(initial);
      resize.disconnect();
      off();
      writeText(key, String(untrack(() => progress)));
    };
  });

  function openFind(): void {
    menu = null;
    finding = true;
    void tick().then(() => find?.focus());
  }

  $effect(() => {
    if (!pdf) return reader?.find.register(openFind);
  });

  $effect(() => {
    if (!menu) return;
    return on(
      document,
      'pointerdown',
      (event) => {
        if (event.target instanceof Node && !menuAnchor?.contains(event.target)) menu = null;
      },
      { capture: true }
    );
  });

  $effect(() =>
    on(
      window,
      'keydown',
      (event) => {
        if (event.defaultPrevented || event.isComposing) return;
        if (
          (embedded || modal) &&
          !pdf &&
          (event.ctrlKey || event.metaKey) &&
          event.key.toLowerCase() === 'f'
        ) {
          event.preventDefault();
          event.stopPropagation();
          openFind();
          return;
        }
        if (event.key !== 'Escape') return;
        if (!menu && !finding) return;
        event.preventDefault();
        event.stopPropagation();
        if (menu) {
          menu = menu === 'settings' ? 'actions' : null;
          return;
        }
        finding = false;
        viewport?.focus();
      },
      { capture: true }
    )
  );

  function jump(): void {
    menu = null;
    afterClosing(modal, onClose, () => onJump(eventId));
  }

  function showPage(total: number): void {
    pages = total;
    page = Math.min(total, Math.max(1, Number(readText(positionKey)) || 1));
  }

  function turn(step: number): void {
    page += step;
    writeText(positionKey, String(page));
  }
</script>

{#snippet actions()}
  <div class="options" bind:this={menuAnchor}>
    <PanelHeaderButton
      label={i18n.t('timeline.moreActions')}
      aria-expanded={menu !== null}
      onclick={() => (menu = menu ? null : 'actions')}><DotsThreeVerticalIcon /></PanelHeaderButton
    >
    {#if menu}
      <div class="menu-surface reader-menu">
        {#if menu === 'settings'}
          <button class="menu-item" type="button" onclick={() => (menu = 'actions')}>
            <CaretLeftIcon />{i18n.t('reader.settings')}
          </button>
          <div class="setting">
            {i18n.t('reader.size')}
            <div class="stepper">
              <PanelHeaderButton
                label={i18n.t('reader.smaller')}
                disabled={settings.size <= 12}
                onclick={() => settings.size--}><MinusIcon /></PanelHeaderButton
              >
              {settings.size}
              <PanelHeaderButton
                label={i18n.t('reader.larger')}
                disabled={settings.size >= 32}
                onclick={() => settings.size++}><PlusIcon /></PanelHeaderButton
              >
            </div>
          </div>
          <label class="setting"
            >{i18n.t('reader.spacing')}
            <select class="form-control" bind:value={settings.spacing}>
              <option value={1.25}>{i18n.t('reader.compact')}</option>
              <option value={1.6}>{i18n.t('reader.normal')}</option>
              <option value={2}>{i18n.t('reader.relaxed')}</option>
            </select>
          </label>
          <label class="setting"
            >{i18n.t('settings.fontFamily')}
            <select class="form-control" bind:value={settings.font}>
              <option value="inherit">{i18n.t('reader.defaultFont')}</option>
              <option value="serif">{i18n.t('reader.serif')}</option>
              <option value="monospace">{i18n.t('reader.mono')}</option>
            </select>
          </label>
          <label class="setting"
            >{i18n.t('reader.wrap')}<input type="checkbox" bind:checked={settings.wrap} /></label
          >
          {#if mode === 'source'}
            <label class="setting"
              >{i18n.t('timeline.codeLineNumbers')}<input
                type="checkbox"
                bind:checked={settings.lines}
              /></label
            >
          {/if}
          <button class="menu-item" type="button" onclick={() => (settings = { ...defaults })}>
            {i18n.t('common.reset')}
          </button>
        {:else}
          {#if !pdf}
            <button class="menu-item" type="button" onclick={openFind}>
              <MagnifyingGlassIcon />{i18n.t('reader.find')}
            </button>
          {/if}
          <button class="menu-item" type="button" onclick={jump}>
            <ChatCenteredTextIcon />{i18n.t('common.jumpToMessage')}
          </button>
          {#if !pdf}
            <button class="menu-item" type="button" onclick={() => (menu = 'settings')}>
              <TextAaIcon />{i18n.t('reader.settings')}<CaretRightIcon />
            </button>
            {#if markdown}
              <button
                class="menu-item"
                type="button"
                onclick={() => {
                  menu = null;
                  mode = mode === 'source' ? 'rendered' : 'source';
                }}
              >
                <CodeIcon />{i18n.t(mode === 'source' ? 'reader.render' : 'reader.source')}
              </button>
            {/if}
            <button
              class="menu-item"
              type="button"
              disabled={docx ? !body : text === null}
              onclick={() => {
                menu = null;
                const content = docx ? body?.innerText : text;
                if (content != null) void copied.copy(content);
              }}
            >
              <CopyIcon />{i18n.t(copied.value ? 'common.copied' : 'timeline.copyAll')}
            </button>
          {/if}
          {#if reader}
            <button
              class="menu-item"
              type="button"
              onclick={() => {
                menu = null;
                reader.copyLink(eventId, roomId);
              }}
            >
              <LinkIcon />{i18n.t('reader.copyLink')}
            </button>
            {#if reader.canForward(eventId)}
              <button
                class="menu-item"
                type="button"
                onclick={() => {
                  menu = null;
                  onCompose?.();
                  reader.forward(eventId, roomId);
                }}
              >
                <ShareFatIcon />{i18n.t('timeline.forwardMessage')}
              </button>
            {/if}
          {/if}
          <button
            class="menu-item"
            type="button"
            disabled={!resource.url}
            onclick={() => {
              menu = null;
              if (resource.url) void downloadUrl(resource.url, file.filename);
            }}
          >
            <DownloadSimpleIcon />{i18n.t('common.download')}
          </button>
        {/if}
      </div>
    {/if}
  </div>
{/snippet}

{#snippet content()}
  <div class="reader">
    {#if finding && !pdf}
      <DocumentFind
        bind:this={find}
        {body}
        {viewport}
        {query}
        {start}
        onClose={() => (finding = false)}
      />
    {/if}
    {#if resource.failed || failed}
      <p role="alert">{i18n.t('timeline.mediaUnavailable')}</p>
    {:else if resource.url && pdf}
      <div class="stepper pdf-controls">
        <PanelHeaderButton
          label={i18n.t('pdf.previousPage')}
          disabled={page <= 1}
          onclick={() => turn(-1)}><CaretLeftIcon /></PanelHeaderButton
        >
        <span>{page} / {pages}</span>
        <PanelHeaderButton
          label={i18n.t('pdf.nextPage')}
          disabled={page >= pages}
          onclick={() => turn(1)}><CaretRightIcon /></PanelHeaderButton
        >
        <PanelHeaderButton
          label={i18n.t('viewer.zoomOut')}
          disabled={zoom <= 0.5}
          onclick={() => (zoom -= 0.25)}><MinusIcon /></PanelHeaderButton
        >
        <span>{Math.round(zoom * 100)}%</span>
        <PanelHeaderButton
          label={i18n.t('viewer.zoomIn')}
          disabled={zoom >= 4}
          onclick={() => (zoom += 0.25)}><PlusIcon /></PanelHeaderButton
        >
      </div>
      <div class="pdf-frame">
        <PdfViewer src={resource.url} name={file.filename} {page} {zoom} onPages={showPage} />
      </div>
    {:else if text !== null || docxHtml !== null}
      <div
        class="viewport"
        role="region"
        aria-label={file.filename}
        tabindex="-1"
        bind:this={viewport}
      >
        {#key mode + String(numbered)}
          <div
            class="document"
            class:docx
            bind:this={body}
            dir="auto"
            data-wrapped={settings.wrap ? '' : undefined}
            data-line-numbers={numbered ? '' : undefined}
            style:font-size={settings.size + 'px'}
            style:font-family={settings.font}
            style:--line-height-body={String(settings.spacing)}
            style:--code-line-height={settings.spacing + 'em'}
          >
            {#if docxHtml !== null}
              <!-- eslint-disable-next-line svelte/no-at-html-tags -- renderDocx sanitizes the converted HTML -->
              {@html docxHtml}
            {:else if html}
              <FormattedBody {html} keepMentionText />
            {:else}
              <pre class="code-body"><code {@attach numbered ? splitCodeLines : undefined}
                  >{text}</code
                ></pre>
            {/if}
          </div>
          <AttachmentSelection
            {body}
            {roomId}
            {eventId}
            {mode}
            {quote}
            {galleryIndex}
            {canCompose}
          />
        {/key}
      </div>
      <div class="progress" style:transform={`scaleX(${progress})`}></div>
    {:else}
      <Spinner small />
    {/if}
  </div>
{/snippet}

{#if embedded}
  <section class="embedded">
    <PanelHeader title={file.filename}>
      {#snippet suffix()}
        {@render actions()}
        <PanelHeaderButton label={i18n.t('timeline.closeFile')} onclick={onClose}
          ><XIcon /></PanelHeaderButton
        >
      {/snippet}
    </PanelHeader>
    {@render content()}
  </section>
{:else}
  <RoomSidePanel
    title={file.filename}
    closeLabel={i18n.t('timeline.closeFile')}
    resizeLabel={i18n.t('reader.resize')}
    widthKey="sable-document-width"
    body="flush"
    {modal}
    {onClose}
    {actions}
  >
    {@render content()}
  </RoomSidePanel>
{/if}

<style>
  .embedded,
  .reader {
    background: var(--bg-container);
    color: var(--bg-on-container);
    display: flex;
    flex-direction: column;
    height: 100%;
    min-height: 0;
    min-width: 0;
  }

  .viewport,
  .pdf-frame {
    flex: 1;
    min-height: 0;
    overflow: auto;
    overscroll-behavior: contain;
  }

  .document {
    line-height: var(--line-height-body);
    padding: var(--space-400);
    user-select: text;
  }

  .document:not([data-wrapped]) {
    min-width: max-content;
  }

  .docx[data-wrapped] {
    overflow-wrap: anywhere;
  }

  .docx :global(img) {
    height: auto;
    max-width: 100%;
  }

  .docx :global(table) {
    border-collapse: collapse;
  }

  .docx :global(td),
  .docx :global(th) {
    border: var(--border-width) solid var(--surface-container-line);
    padding: var(--space-100) var(--space-200);
  }

  .document pre,
  .document code {
    font: inherit;
    margin: 0;
    user-select: text;
  }

  .progress {
    background: var(--primary-main);
    flex: 0 0 3px;
    transform-origin: left;
  }

  .options {
    position: relative;
  }

  .reader-menu {
    --menu-max-height: min(30rem, 75dvh);
    --menu-item-height: var(--control-height-400);

    inset-block-start: calc(100% + var(--space-100));
    inset-inline-end: 0;
    max-width: min(19rem, calc(100vw - 5rem));
    position: absolute;
    width: max-content;
    z-index: 1;
  }

  .reader-menu .menu-item {
    min-height: var(--control-height-400);
  }

  .stepper,
  .setting {
    align-items: center;
    display: flex;
    gap: var(--space-100);
  }

  .setting {
    gap: var(--space-300);
    justify-content: space-between;
    min-height: var(--control-height-400);
    padding-inline: var(--space-200);
  }

  .pdf-controls {
    flex-wrap: wrap;
    font-size: var(--font-size-small);
    justify-content: center;
    padding: var(--space-100);
  }
</style>
