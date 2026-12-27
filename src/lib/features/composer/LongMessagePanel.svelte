<script lang="ts">
  import FileTextIcon from 'phosphor-svelte/lib/FileTextIcon';
  import RowsIcon from 'phosphor-svelte/lib/RowsIcon';
  import CaretLeftIcon from 'phosphor-svelte/lib/CaretLeftIcon';
  import CaretRightIcon from 'phosphor-svelte/lib/CaretRightIcon';

  import { i18n } from '#lib/i18n.js';
  import { preferences } from '#lib/settings/preferences.svelte.js';
  import { formatByteSize } from '#lib/ui/byte-size.js';
  import { isComposingKey } from '#lib/ui/shortcuts/binding.js';
  import { suppressBanners } from '#lib/ui/banner-suppression.svelte.js';
  import DialogFrame from '#lib/ui/primitives/DialogFrame.svelte';
  import Button from '#lib/ui/primitives/Button.svelte';
  import IconButton from '#lib/ui/primitives/IconButton.svelte';
  import FormattedBody from '#lib/features/room/messages/FormattedBody.svelte';
  import type { ComposerMessage } from './editor/serialize';
  import type { LongMessage, LongMessageChoice } from './long-message';

  interface Props {
    article: LongMessage;
    canCreateThread: boolean;
    desktop: boolean;
    onSend: (choice: LongMessageChoice) => void;
    onClose: () => void;
  }

  let { article, canCreateThread, desktop, onSend, onClose }: Props = $props();
  const modes = ['file', 'split'] as const;
  type Mode = (typeof modes)[number];
  let active = $state<Mode>(preferences.longMessageMode === 'split' ? 'split' : 'file');
  let threaded = $state(preferences.longMessageThread);
  let remember = $state(false);
  let customTitle = $state<string>();
  let title = $derived(customTitle ?? article.title);
  let thread = $derived(threaded && canCreateThread);
  let parts = $derived(article.split(thread));
  let canSplit = $derived(parts.length > 0 && (!thread || title.trim() !== ''));
  let page = $state(0);
  let index = $derived(Math.min(page, parts.length - 1));
  let preview = $state(false);
  let panel = $state<HTMLElement>();
  let heading = $derived(i18n.t('composer.longHeading'));
  let fileSize = $derived(formatByteSize(article.file.size));
  let fileLabel = $derived(i18n.t('settings.longMessageFile'));
  let splitLabel = $derived(i18n.t('settings.longMessageSplit'));
  $effect(suppressBanners);

  export function select(mode = active): void {
    active = mode;
    if (mode === 'file') {
      onSend({ mode, file: article.file, remember });
      return;
    }
    if (!canSplit) {
      panel?.querySelector<HTMLInputElement>('input[type="text"]')?.focus();
      return;
    }
    onSend({ mode, parts, remember, title: thread ? title.trim() : null });
  }

  export function toggle(): void {
    active = active === 'file' ? 'split' : 'file';
  }

  function outside(event: PointerEvent): void {
    if (preview || !(event.target instanceof Element)) return;
    if (panel?.closest('.composer')?.contains(event.target)) return;
    if (event.target.closest('[role="dialog"]')) return;
    onClose();
  }
</script>

<svelte:window onpointerdown={outside} />

{#snippet text(message: ComposerMessage)}
  <div class="content" dir="auto">
    {#if message.formatted}
      <FormattedBody html={message.formatted} keepMentionText />
    {:else}
      <div class="plain">{message.body}</div>
    {/if}
  </div>
{/snippet}

{#snippet details()}
  {#if active === 'file'}
    <p class="note">{i18n.t('composer.longFileHint')}</p>
    <div class="caption">{article.file.name} · {fileSize}</div>
    {@render text(article.message)}
  {:else}
    <p class="note">
      {i18n.t(thread ? 'settings.longMessageThreadHint' : 'composer.longSplitHint')}
    </p>
    {#if thread}
      <div class="caption">{i18n.t('composer.longTitle')}</div>
      <strong>{title}</strong>
    {/if}
    {#if parts.length === 0}
      <p>{i18n.t('composer.longCannotSplit')}</p>
    {:else if desktop}
      <div class="pager">
        <IconButton
          label={i18n.t('composer.longPrevious')}
          disabled={index === 0}
          variant="ghost"
          size="small"
          onclick={() => (page = index - 1)}><CaretLeftIcon /></IconButton
        >
        <span>{i18n.t('composer.longPart', { index: index + 1, total: parts.length })}</span>
        <IconButton
          label={i18n.t('composer.longNext')}
          disabled={index === parts.length - 1}
          variant="ghost"
          size="small"
          onclick={() => (page = index + 1)}><CaretRightIcon /></IconButton
        >
      </div>
      {#key parts[index]}
        {@render text(parts[index])}
      {/key}
    {:else}
      {#each parts as part, partIndex (part)}
        <div class="caption">
          {i18n.t('composer.longPart', { index: partIndex + 1, total: parts.length })}
        </div>
        {@render text(part)}
      {/each}
    {/if}
  {/if}
{/snippet}

<div class="long-message composer-autocomplete" role="group" aria-label={heading} bind:this={panel}>
  <header>
    <strong>{heading}</strong>
    <label><input type="checkbox" bind:checked={remember} />{i18n.t('composer.longRemember')}</label
    >
    <IconButton label={i18n.t('common.close')} variant="ghost" size="small" onclick={onClose}
      >×</IconButton
    >
  </header>
  <div class="layout" class:desktop>
    <div class="options">
      {#each modes as mode (mode)}
        {@const label = mode === 'file' ? fileLabel : splitLabel}
        <div class="choice" class:active={active === mode}>
          <button
            type="button"
            aria-label={label}
            class="method"
            onpointerenter={(event) => {
              if (event.pointerType === 'mouse') active = mode;
            }}
            onfocus={() => (active = mode)}
            onclick={() => select(mode)}
          >
            {#if mode === 'file'}<FileTextIcon size="1.25rem" />{:else}<RowsIcon
                size="1.25rem"
              />{/if}
            <span>
              {label}
              <small
                >{mode === 'file'
                  ? fileSize
                  : i18n.t('composer.longParts', { count: parts.length })}</small
              >
            </span>
          </button>
          {#if !desktop}
            <Button
              variant="ghost"
              size="small"
              aria-label={i18n.t('composer.longPreviewMode', { mode: label })}
              onclick={() => {
                active = mode;
                preview = true;
              }}>{i18n.t('composer.longPreview')} ›</Button
            >
          {/if}
        </div>
      {/each}
      {#if canCreateThread}
        <label>
          <input type="checkbox" bind:checked={threaded} onchange={() => (active = 'split')} />
          {i18n.t('settings.longMessageThread')}
        </label>
        {#if threaded}
          <input
            type="text"
            aria-label={i18n.t('composer.longTitle')}
            placeholder={i18n.t('composer.longTitlePlaceholder')}
            value={title}
            maxlength="200"
            onfocus={() => (active = 'split')}
            oninput={(event) => (customTitle = event.currentTarget.value)}
            onkeydown={(event) => {
              if (isComposingKey(event)) return;
              if (event.key === 'Enter') select('split');
              if (event.key === 'Escape') onClose();
            }}
          />
        {/if}
      {/if}
    </div>
    {#if desktop}
      <div class="reading">
        {@render details()}
      </div>
    {/if}
  </div>
</div>

{#if !desktop && preview}
  <DialogFrame
    bind:open={preview}
    variant="fullscreen"
    label={active === 'file' ? fileLabel : splitLabel}
  >
    <div class="mobile">
      <header>
        <Button variant="ghost" onclick={() => (preview = false)}>{i18n.t('common.back')}</Button>
        <strong>{active === 'file' ? fileLabel : splitLabel}</strong>
        <Button
          variant="primary"
          disabled={active === 'split' && !canSplit}
          onclick={() => select()}
        >
          {i18n.t('timeline.sendMessage')}
        </Button>
      </header>
      <div class="reading">
        {@render details()}
      </div>
    </div>
  </DialogFrame>
{/if}

<style>
  .long-message {
    background: var(--surface-container);
    border: var(--border-width) solid var(--surface-container-line);
    border-radius: var(--radius);
    bottom: calc(100% + 0.5rem);
    box-shadow: var(--shadow-float);
    color: var(--surface-on-container);
    display: flex;
    flex-direction: column;
    inset-inline: 0;
    max-height: min(25rem, calc((100dvh - var(--keyboard-overlap)) * 0.54));
    overflow: auto;
    position: absolute;
    z-index: var(--layer-overlay);
  }

  header,
  .choice,
  .method,
  label,
  .pager {
    align-items: center;
    display: flex;
    gap: var(--space-200);
  }

  header {
    border-bottom: var(--border-width) solid var(--surface-container-line);
    flex-wrap: wrap;
    font-size: var(--font-size-small);
    justify-content: space-between;
    padding: var(--space-100) var(--space-300);
  }

  .long-message header strong {
    flex: 1 1 auto;
  }

  .layout {
    display: grid;
    min-height: 0;
  }

  .desktop {
    grid-template-columns: minmax(10rem, 34%) minmax(0, 1fr);
  }

  .options {
    display: flex;
    flex-direction: column;
    gap: var(--space-100);
    min-width: 0;
    overflow: auto;
    padding: var(--space-200);
  }

  .choice {
    border-radius: var(--radius-inner);
    justify-content: space-between;
  }

  .choice.active {
    background: var(--surface-container-active);
  }

  .method {
    background: transparent;
    border: none;
    color: inherit;
    cursor: pointer;
    flex: 1;
    font: inherit;
    font-size: var(--font-size-label);
    min-width: 0;
    padding: var(--space-200);
    text-align: start;
  }

  label,
  small,
  .note,
  .pager,
  .caption {
    color: var(--surface-var-on-container);
    font-size: var(--font-size-small);
  }

  label {
    cursor: pointer;
    padding: var(--space-100) var(--space-200);
  }

  input[type='text'] {
    background: var(--surface-var-container);
    border: var(--border-width) solid var(--surface-var-container-line);
    border-radius: var(--radius-inner);
    color: var(--surface-var-on-container);
    font: inherit;
    min-width: 0;
    padding: var(--space-200);
  }

  small {
    display: block;
    margin-block-start: var(--space-050);
  }

  .reading {
    flex: 1;
    min-height: 0;
    overflow: auto;
    overflow-wrap: anywhere;
    padding: var(--space-300);
    user-select: text;
  }

  .desktop .reading {
    border-inline-start: var(--border-width) solid var(--surface-container-line);
    display: flex;
    flex-direction: column;
    gap: var(--space-100);
  }

  .note {
    margin: 0;
  }

  .caption {
    font-weight: var(--font-weight-medium);
    padding-block: var(--space-150);
  }

  .pager {
    justify-content: center;
  }

  .desktop .content {
    overflow: auto;
  }

  .plain {
    white-space: pre-wrap;
  }

  .mobile {
    display: flex;
    flex-direction: column;
    height: 100%;
  }

  .mobile .caption {
    border-bottom: var(--border-width) solid var(--surface-container-line);
    margin-block: var(--space-300) var(--space-100);
  }
</style>
