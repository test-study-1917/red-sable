import { i18n } from '#lib/i18n.js';
import { isAndroid } from '#lib/platform/os.js';
import type { MessageActions } from './message-menu-items';

type QuoteActions = Pick<MessageActions, 'onQuoteReply' | 'onQuoteMarkdown'>;

declare global {
  interface Window {
    __sableQuoteSelection?: (action?: 'reply' | 'markdown') => string[] | undefined;
  }
}

const owners = new WeakMap<Node, () => QuoteActions | null>();

// Resolve again on tap: the native handles may have moved since the toolbar opened.
function quoteSelection(action?: 'reply' | 'markdown'): string[] | undefined {
  const selection = getSelection();
  if (!selection || selection.isCollapsed) return;
  for (let node = selection.anchorNode; node; node = node.parentNode) {
    const owner = owners.get(node);
    if (!owner) continue;
    const actions = owner();
    if (!actions?.onQuoteReply || !actions.onQuoteMarkdown) return;
    if (!action) return [i18n.t('timeline.reply'), i18n.t('timeline.mdQuote')];
    selection.removeAllRanges();
    const run = action === 'reply' ? actions.onQuoteReply : actions.onQuoteMarkdown;
    run();
    return;
  }
}

export function androidQuoteMenu(node: HTMLElement, actions: () => QuoteActions | null) {
  if (!isAndroid()) return;
  window.__sableQuoteSelection = quoteSelection;
  owners.set(node, actions);
  return () => {
    owners.delete(node);
  };
}
