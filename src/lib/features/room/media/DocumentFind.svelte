<script lang="ts">
  import { untrack } from 'svelte';
  import escapeStringRegexp from 'escape-string-regexp';
  import CaretUpIcon from 'phosphor-svelte/lib/CaretUpIcon';
  import CaretDownIcon from 'phosphor-svelte/lib/CaretDownIcon';
  import XIcon from 'phosphor-svelte/lib/XIcon';
  import { i18n } from '#lib/i18n.js';
  import { isComposingKey } from '#lib/ui/shortcuts/binding.js';
  import PanelHeaderButton from '#lib/ui/primitives/PanelHeaderButton.svelte';
  import '#lib/ui/primitives/form-control.css';
  import { quoteDocument } from '../messages/selected-quote';

  interface Props {
    body?: HTMLElement;
    viewport?: HTMLElement;
    query?: string;
    start?: number;
    onClose: () => void;
  }

  let { body, viewport, query = '', start = 0, onClose }: Props = $props();
  let text = $state(untrack(() => query));
  let input = $state<HTMLInputElement>();
  let doc = $derived(body && quoteDocument(body));
  let matches = $derived.by(() => {
    if (!doc || !text) return [];
    const pattern = new RegExp(escapeStringRegexp(text), 'giu');
    return Array.from(doc.body.matchAll(pattern), (match) => match.index);
  });
  let current = $derived(text === query ? Math.max(0, matches.indexOf(start)) : 0);

  export function focus(): void {
    input?.focus();
    input?.select();
  }

  function move(step: number): void {
    if (matches.length) current = (current + step + matches.length) % matches.length;
  }

  $effect(() => {
    const count = matches.length;
    if (!doc || !viewport || count === 0) return;
    const parts = doc.parts;
    // Keep the full count, but avoid creating a DOM Range for every occurrence
    // of a common character in a book-length document.
    const from = Math.max(0, current - 250);
    const through = Math.min(count, current + 251);
    const all = new Highlight();
    const active = new Highlight();
    active.priority = 1;
    let part = 0;
    for (let i = from; i < through; i++) {
      const offset = matches[i];
      const end = offset + text.length;
      while (part < parts.length && parts[part].end <= offset) part++;
      if (part === parts.length || parts[part].start >= end) continue;
      const first = parts[part];
      while (part + 1 < parts.length && parts[part + 1].start < end) part++;
      const last = parts[part];
      const range = document.createRange();
      range.setStart(first.node, Math.max(0, offset - first.start));
      range.setEnd(last.node, Math.min(last.end, end) - last.start);
      if (i !== current) {
        all.add(range);
        continue;
      }
      active.add(range);
      const rect = range.getBoundingClientRect();
      const frame = viewport.getBoundingClientRect();
      viewport.scrollTop += rect.top - frame.top + (rect.height - frame.height) / 2;
      if (rect.left < frame.left || rect.right > frame.right) {
        viewport.scrollLeft += rect.left - frame.left - frame.width / 4;
      }
    }
    CSS.highlights.set('reader-match', all);
    CSS.highlights.set('reader-current', active);
    return () => {
      CSS.highlights.delete('reader-match');
      CSS.highlights.delete('reader-current');
    };
  });
</script>

<div class="find">
  <input
    class="form-control"
    bind:this={input}
    bind:value={text}
    type="search"
    aria-label={i18n.t('reader.find')}
    placeholder={i18n.t('reader.find')}
    onkeydown={(event) => {
      if (event.key === 'Enter' && !isComposingKey(event)) {
        event.preventDefault();
        move(event.shiftKey ? -1 : 1);
      }
    }}
  />
  {#if text}
    <span aria-live="polite">{matches.length ? current + 1 : 0}/{matches.length}</span>
  {/if}
  <PanelHeaderButton
    label={i18n.t('reader.previous')}
    disabled={!matches.length}
    onclick={() => move(-1)}
  >
    <CaretUpIcon />
  </PanelHeaderButton>
  <PanelHeaderButton
    label={i18n.t('reader.next')}
    disabled={!matches.length}
    onclick={() => move(1)}
  >
    <CaretDownIcon />
  </PanelHeaderButton>
  <PanelHeaderButton label={i18n.t('search.close')} onclick={onClose}><XIcon /></PanelHeaderButton>
</div>

<style>
  .find {
    align-items: center;
    display: flex;
    flex-wrap: wrap;
    font-size: var(--font-size-small);
    gap: var(--space-100);
    padding: var(--space-200);
  }

  .find input {
    flex: 1;
    min-width: 5rem;
  }

  :global(::highlight(reader-match)) {
    background-color: var(--warn-container);
    color: var(--warn-on-container);
  }

  :global(::highlight(reader-current)) {
    background-color: var(--primary-main);
    color: var(--primary-on-main);
  }
</style>
