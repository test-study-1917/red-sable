<script lang="ts">
  import { on } from 'svelte/events';
  import type { SelectedQuote } from '#src/generated/protocol';
  import { i18n } from '#lib/i18n.js';
  import { toasts } from '#lib/ui/toasts.svelte.js';
  import { androidQuoteMenu } from '../messages/android-quote.js';
  import MessageContextMenu from '../messages/MessageContextMenu.svelte';
  import { OpenMessageMenu } from '../messages/message-menu-open.svelte.js';
  import { revealQuote } from '../messages/quote-focus.svelte.js';
  import { markQuote } from '../messages/selected-quote.js';
  import { selectedQuote, withSelectedText } from '../timeline/timeline-item-selection.js';
  import { getAttachmentReader } from './attachment-reader';

  interface Props {
    body: HTMLElement | undefined;
    roomId: string;
    eventId: string;
    mode: 'rendered' | 'source';
    galleryIndex?: number;
    quote?: SelectedQuote;
    canCompose: boolean;
  }

  let { body, roomId, eventId, mode, galleryIndex, quote, canCompose }: Props = $props();
  const reader = getAttachmentReader();
  const menu = new OpenMessageMenu();

  function actions() {
    const selected = selectedQuote(body ?? null, { rendered: mode === 'rendered', galleryIndex });
    if (!selected) return null;
    const available =
      canCompose && reader?.canPost
        ? {
            onQuoteReply: () => reader.reply(eventId, selected),
            onQuoteMarkdown: () => reader.insertQuote(selected.text),
          }
        : {};
    return withSelectedText(available, selected.text);
  }

  $effect(() => {
    const node = body;
    if (!node) return;
    const detachNative = androidQuoteMenu(node, actions);
    if (detachNative) return detachNative;

    const open = () => {
      const selection = getSelection();
      if (!selection || selection.isCollapsed || !node.contains(selection.anchorNode)) return;
      const items = actions();
      if (!items) return;
      const rect = selection.getRangeAt(0).getBoundingClientRect();
      menu.open(eventId, { x: rect.left, y: rect.bottom }, () => items);
    };
    let touch = false;
    let timer: ReturnType<typeof setTimeout>;
    const down = on(node, 'pointerdown', (event) => {
      touch = event.pointerType !== 'mouse';
    });
    const up = on(node, 'pointerup', (event) => {
      if (!touch && event.button === 0) open();
    });
    const changed = on(document, 'selectionchange', () => {
      if (!touch) return;
      clearTimeout(timer);
      timer = setTimeout(open, 450);
    });
    return () => {
      down();
      up();
      changed();
      clearTimeout(timer);
    };
  });

  $effect(() => {
    const node = body;
    const passage = quote;
    if (!node || !passage?.attachment || passage.attachment.rendered !== (mode === 'rendered'))
      return;
    const target = { eventId, roomId, quote: passage, startedAt: Date.now() };
    let cleanup: (() => void) | undefined;
    const frame = requestAnimationFrame(() => {
      const clear = markQuote(node, passage);
      if (!clear) {
        toasts.info(i18n.t('timeline.quoteChanged'));
        return;
      }
      const marks = node.querySelectorAll<HTMLElement>('.quoted-passage-highlight');
      const stop = revealQuote(target, marks);
      cleanup = () => {
        stop();
        clear();
      };
    });
    return () => {
      cancelAnimationFrame(frame);
      cleanup?.();
    };
  });
</script>

<MessageContextMenu {menu} portal={body?.closest('dialog') ?? undefined} />
