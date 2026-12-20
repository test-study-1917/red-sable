<script lang="ts">
  import { untrack } from 'svelte';
  import LockKeyIcon from 'phosphor-svelte/lib/LockKeyIcon';

  import { appName } from '#lib/deployment/brand.js';
  import { i18n } from '#lib/i18n.js';
  import { appLock } from '#lib/platform/app-lock.svelte.js';
  import Button from '#lib/ui/primitives/Button.svelte';

  let visibilityState = $state<DocumentVisibilityState>();

  $effect(() => {
    if (appLock.locked && visibilityState === 'visible') untrack(() => void appLock.unlock());
  });
</script>

<svelte:document bind:visibilityState />

<dialog
  class="lock"
  aria-labelledby="app-lock-title"
  oncancel={(event) => {
    event.preventDefault();
  }}
  {@attach (dialog) => {
    if (!appLock.locked) return;
    dialog.showModal();
    return () => {
      dialog.close();
    };
  }}
>
  <LockKeyIcon size={48} />
  <h1 id="app-lock-title">{i18n.t('appLock.title', { name: appName() })}</h1>
  {#if appLock.needsCredential}
    <p>{i18n.t('settings.appLockNeedsCredential')}</p>
  {/if}
  <Button variant="primary" onclick={() => void appLock.unlock()}>
    {i18n.t('appLock.unlock')}
  </Button>
</dialog>

<style>
  .lock {
    align-items: center;
    background: var(--bg-container);
    border: 0;
    box-sizing: border-box;
    color: var(--bg-on-container);
    flex-direction: column;
    gap: var(--space-400);
    height: 100dvh;
    justify-content: center;
    margin: 0;
    max-height: none;
    max-width: none;
    padding: var(--space-700);
    text-align: center;
    width: 100vw;
  }

  .lock[open] {
    display: flex;
  }

  h1 {
    font-size: var(--font-size-heading);
    margin: 0;
  }
</style>
