<script lang="ts">
  import type { Snippet } from 'svelte';
  import type { MemberView, TimelineItemView } from '#src/generated/protocol';

  import { redactName } from '#lib/privacy/redact.js';
  import { i18n } from '#lib/i18n.js';

  import { memberName } from '../members/members.js';
  import { stateEventSubject, stateEventText, type Translate } from './state-event-text';
  import StateEventSubjectName from '../members/StateEventSubjectName.svelte';

  interface Props {
    item: TimelineItemView;
    members?: readonly MemberView[];
    onSenderProfile?: (userId: string, anchor: HTMLElement) => void;
    reaction?: Snippet;
  }

  let { item, members = [], onSenderProfile, reaction }: Props = $props();
  const REACTION_MARKER = '\u0001';
  const translate: Translate = (key, values) => {
    if (!values) return i18n.t(key);
    const params = { ...values };
    if (typeof params.user === 'string') params.user = redactName(params.user, '');
    if (typeof params.actor === 'string') params.actor = redactName(params.actor, '');
    if (reaction && key === 'timeline.hiddenReaction') params.key = REACTION_MARKER;
    return i18n.t(key, params);
  };
  let subject = $derived(onSenderProfile ? stateEventSubject(item, translate) : null);
  let subjectName = $derived(
    subject && subject.name === subject.userId ? memberName(members, subject.userId) : subject?.name
  );
</script>

{#snippet textWithReaction(text: string)}
  {#if reaction}
    {#each text.split(REACTION_MARKER) as part, index (index)}
      {#if index > 0}{@render reaction()}{/if}{part}
    {/each}
  {:else}{text}{/if}
{/snippet}

<span class="state-event-text"
  >{#if subject}{@render textWithReaction(subject.before)}<StateEventSubjectName
      userId={subject.userId}
      name={subjectName ?? subject.name}
      onProfile={onSenderProfile}
    />{@render textWithReaction(subject.after)}{:else}{@render textWithReaction(
      stateEventText(item, translate)
    )}{/if}</span
>

<style>
  .state-event-text {
    display: inline;
  }
</style>
