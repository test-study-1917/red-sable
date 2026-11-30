<script lang="ts">
  import { resolve } from '$app/paths';
  import ArrowLeftIcon from 'phosphor-svelte/lib/ArrowLeftIcon';
  import LinkButton from '#lib/ui/primitives/LinkButton.svelte';
  import BookmarkList from '#lib/features/inbox/BookmarkList.svelte';
  import { i18n } from '#lib/i18n.js';
  import AppPageShell from '#lib/ui/primitives/AppPageShell.svelte';
</script>

<AppPageShell title={i18n.t('inbox.bookmarks')} density="compact">
  {#snippet actions()}
    <LinkButton href={resolve('/(app)/inbox')} variant="ghost">
      <ArrowLeftIcon class="mirror-rtl" aria-hidden="true" />
      {i18n.t('nav.inbox')}
    </LinkButton>
  {/snippet}
  <BookmarkList standalone />
</AppPageShell>
