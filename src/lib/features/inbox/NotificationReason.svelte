<script lang="ts">
  import ArrowBendUpLeftIcon from 'phosphor-svelte/lib/ArrowBendUpLeftIcon';
  import AtIcon from 'phosphor-svelte/lib/AtIcon';
  import ThreadIcon from 'phosphor-svelte/lib/ScribbleLoopIcon';
  import type { InboxItemView, TimelineItemView } from '#src/generated/protocol';
  import type { ClassValue } from 'svelte/elements';

  import { useEventItems } from '#lib/features/room/messages/event-items.svelte.js';
  import { replyPreviewBody } from '#lib/features/room/messages/reply-preview.js';
  import { i18n } from '#lib/i18n.js';

  let {
    item,
    class: className,
    focused = false,
    message,
  }: {
    item: InboxItemView;
    class?: ClassValue;
    focused?: boolean;
    message?: TimelineItemView | null;
  } = $props();
  const eventItems = useEventItems();

  let reply = $derived(
    focused
      ? item.kind === 'reply' || !!item.reply_to_event_id
      : item.reply || (eventItems.get(item.room_id, item.event_id)?.in_reply_to ?? null) !== null
  );
  let original = $derived(
    focused && item.reply_to_event_id && !message?.in_reply_to
      ? eventItems.get(item.room_id, item.reply_to_event_id)
      : null
  );
  let threadTitle = $derived.by(() => {
    if (!focused || !item.thread_root) return '';
    const root = eventItems.get(item.room_id, item.thread_root);
    return root
      ? (root.forum_title ?? replyPreviewBody(root.content)).replace(/\s+/g, ' ').trim()
      : '';
  });
</script>

{#if reply || (!focused && item.highlight) || item.thread_root}
  <p class={['reason', className]}>
    {#if reply}
      <span
        ><ArrowBendUpLeftIcon class="mirror-rtl" aria-hidden="true" />{i18n.t(
          focused || item.highlight ? 'inbox.repliedToYou' : 'inbox.reply'
        )}</span
      >
    {:else if !focused && item.highlight}
      <span><AtIcon aria-hidden="true" />{i18n.t('inbox.mention')}</span>
    {/if}
    {#if item.thread_root}
      <span class="thread">
        <ThreadIcon aria-hidden="true" />
        <span class="thread-title" title={threadTitle || undefined}>
          {threadTitle || i18n.t('inbox.inThread')}
        </span>
      </span>
    {/if}
  </p>
  {#if original}
    <blockquote>
      {original.content.kind === 'redacted'
        ? i18n.t('timeline.redacted')
        : replyPreviewBody(original.content)}
    </blockquote>
  {/if}
{/if}

<style>
  blockquote {
    border-inline-start: var(--border-width-500) solid var(--surface-container-line);
    margin: var(--space-100) 0;
    max-block-size: 5lh;
    overflow: auto;
    overflow-wrap: anywhere;
    overscroll-behavior-y: contain;
    padding-inline-start: var(--space-300);
    white-space: pre-wrap;
  }

  .reason {
    color: var(--surface-var-on-container);
    display: flex;
    flex-wrap: wrap;
    font-size: var(--font-size-small);
    gap: var(--space-300);
    margin: 0;
  }

  span {
    align-items: center;
    display: inline-flex;
    gap: var(--space-100);
  }

  .thread {
    max-width: 100%;
    min-width: 0;
  }

  .thread :global(svg) {
    flex: none;
  }

  .thread-title {
    display: block;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
</style>
