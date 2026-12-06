<script lang="ts">
  import { resolve } from '$app/paths';
  import { page } from '$app/state';
  import { i18n } from '#lib/i18n.js';
  import type { InboxCounts } from '#src/generated/protocol';
  import { useCoreClient } from '#lib/core/context.js';
  import {
    defaultSettingsSection,
    openSettingsOver,
  } from '#lib/features/settings/settings-navigation.js';
  import { preferences } from '#lib/settings/preferences.svelte.js';
  import { paletteState } from '#lib/ui/shortcuts/palette-state.svelte.js';
  import Tooltip from '#lib/ui/primitives/Tooltip.svelte';
  import BellIcon from 'phosphor-svelte/lib/BellIcon';
  import ChatsIcon from 'phosphor-svelte/lib/ChatsIcon';
  import GearIcon from 'phosphor-svelte/lib/GearIcon';
  import ListMagnifyingGlassIcon from 'phosphor-svelte/lib/ListMagnifyingGlassIcon';
  import AccountSwitcher from './AccountSwitcher.svelte';
  import '#lib/ui/primitives/nav-tab.css';
  import './sidebar-tools.css';
  import { useAlertProviders } from './alerts.js';
  import AlertListButton from './AlertListButton.svelte';

  interface Props {
    mobile?: boolean;
    compact?: boolean;
    onNavigate?: (href: string) => void;
  }

  let { mobile = false, compact = false, onNavigate }: Props = $props();
  const alertProviders = useAlertProviders();
  const core = useCoreClient();
  let inboxCounts = $state.raw<InboxCounts | null>(null);
  let inboxTotal = $derived(inboxCounts?.total ?? 0);
  let unreadRoomActivity = $derived(
    inboxCounts?.room_messages || (preferences.inboxRoomEvents && inboxCounts?.room_events)
  );
  let showInboxDot = $derived(inboxCounts?.direct || unreadRoomActivity);
  $effect(() => {
    inboxCounts = null;
    if (!core.session) return;
    let active = true;
    let serial = 0;
    async function refresh(): Promise<void> {
      const current = ++serial;
      try {
        const response = await core.rpc.notifications.inbox({
          filter: 'all',
          include_read: false,
          focused: true,
          limit: 0,
          before_ts: null,
        });
        if (active && current === serial) {
          inboxCounts = response.counts ?? null;
        }
      } catch (cause) {
        console.warn('[sable inbox bell] unread check failed', cause);
      }
    }
    const stop = core.subscribeEvents((event) => {
      if (event.type === 'inbox_changed') void refresh();
    });
    void refresh();
    return () => {
      active = false;
      stop();
    };
  });

  let hasAlerts = $derived(alertProviders.some((provider) => provider.priority !== null));

  const messagesHref = $derived(resolve(preferences.showHome ? '/(app)/home' : '/(app)/direct'));
  const mobileTools = $derived([
    { href: messagesHref, icon: ChatsIcon, label: 'nav.messages' },
    {
      href: resolve('/(app)/navigate'),
      icon: ListMagnifyingGlassIcon,
      label: 'shortcuts.paletteTitle',
    },
    { href: resolve('/(app)/inbox'), icon: BellIcon, label: 'nav.inbox' },
  ] as const);
  const mobileSlotCount = $derived(mobileTools.length + 1 + (hasAlerts ? 1 : 0));
  const roomListPaths = $derived([messagesHref, '/rooms', '/direct', '/space/']);
  const desktopTools = [
    { href: resolve('/(app)/inbox'), icon: BellIcon, label: 'nav.inbox' },
    { href: resolve('/(app)/settings'), icon: GearIcon, label: 'nav.settings' },
  ] as const;

  function activateTool(event: MouseEvent, href: string): void {
    if (mobile) {
      onNavigate?.(href);
      return;
    }

    if (href === '/settings' && !mobile) {
      openSettingsOver(event, defaultSettingsSection());
      if (event.defaultPrevented) return;
    }

    onNavigate?.(href);
  }

  function toolLabel(item: { href: string | null; label: string }): string {
    if (item.label !== 'nav.inbox') return i18n.t(item.label);
    if (unreadRoomActivity) {
      return inboxTotal > 0
        ? i18n.t('inbox.navCountAndActivity', { count: inboxTotal })
        : i18n.t('inbox.navUnreadActivity');
    }
    if (inboxTotal > 0) {
      return i18n.t(inboxCounts?.direct ? 'inbox.navCountAndDirect' : 'inbox.navCount', {
        count: inboxTotal,
      });
    }
    return i18n.t(inboxCounts?.direct ? 'inbox.navUnreadDirect' : item.label);
  }

  function isToolActive(href: string): boolean {
    if (href === messagesHref)
      return roomListPaths.some((path) => page.url.pathname.startsWith(path));
    return page.url.pathname.startsWith(href);
  }

  let mobileSelectedIndex = $derived.by(() => {
    if (page.url.pathname === '/profile') {
      return mobileSlotCount - 1;
    }

    return mobileTools.findIndex((item) => isToolActive(item.href));
  });
</script>

{#snippet inboxBadge(label: string)}
  {#if label === 'nav.inbox' && (inboxTotal > 0 || showInboxDot)}
    <span class="inbox-badge" aria-hidden="true">
      {#if inboxTotal > 0}<span class="inbox-count">{inboxTotal}</span>{/if}
      {#if showInboxDot}<span class="inbox-dot"></span>{/if}
    </span>
  {/if}
{/snippet}

{#snippet roomSwitcher(toolClass: string, side: 'top' | 'right')}
  {#snippet switcherTrigger({ props }: { props: Record<string, unknown> })}
    <button
      {...props}
      type="button"
      class="quick-tool {toolClass} nav-tab nav-tab-outlined selection-layer"
      aria-label={i18n.t('shortcuts.paletteTitle')}
      onclick={() => (paletteState.open = true)}
    >
      <span class="nav-tab-hit-area" aria-hidden="true"></span>
      <span class="tool-icon" aria-hidden="true"><ListMagnifyingGlassIcon /></span>
    </button>
  {/snippet}
  <Tooltip label={i18n.t('shortcuts.paletteTitle')} {side} trigger={switcherTrigger} />
{/snippet}

{#if mobile}
  <nav
    class={['mobile-tools', { 'selection-active': mobileSelectedIndex >= 0 }]}
    style:--mobile-selected-index={String(Math.max(mobileSelectedIndex, 0))}
    style:--mobile-slot-count={String(mobileSlotCount)}
    aria-label={i18n.t('nav.quickTools')}
  >
    <div class="mobile-tools-row">
      {#each mobileTools as item (item.label)}
        {@const toolActive = isToolActive(item.href)}
        {@const href = item.href}
        <div class="mobile-tool-slot">
          <!-- eslint-disable svelte/no-navigation-without-resolve -- quick tool hrefs are built with resolve() -->
          <a
            class="quick-tool mobile-tool"
            {href}
            onclick={(event) => {
              activateTool(event, href);
            }}
            aria-label={toolLabel(item)}
            aria-current={toolActive ? 'page' : undefined}
            draggable="false"
          >
            <span class="mobile-icon" aria-hidden="true"
              ><item.icon weight={toolActive ? 'fill' : 'regular'} /></span
            >
            {@render inboxBadge(item.label)}
          </a>
          <!-- eslint-enable svelte/no-navigation-without-resolve -->
        </div>
      {/each}
      <div class="mobile-tool-slot" style:display={hasAlerts ? undefined : 'none'}>
        <AlertListButton mode="mobile" />
      </div>
      <div class="mobile-tool-slot">
        <AccountSwitcher mode="mobile" />
      </div>
    </div>
  </nav>
{:else if compact}
  <nav class="compact-tools" aria-label={i18n.t('nav.quickTools')}>
    <AlertListButton mode="compact" />
    {@render roomSwitcher('compact-tool nav-tab-side', 'right')}
    {#each desktopTools as item (item.href)}
      {@const toolActive = isToolActive(item.href)}
      {#snippet trigger({ props }: { props: Record<string, unknown> })}
        <!-- eslint-disable svelte/no-navigation-without-resolve -- quick tool hrefs are built with resolve() -->
        <a
          {...props}
          class="quick-tool compact-tool nav-tab nav-tab-side nav-tab-outlined
          selection-current selection-layer"
          href={item.href}
          onclick={(event) => {
            activateTool(event, item.href);
          }}
          aria-label={toolLabel(item)}
          aria-current={toolActive ? 'page' : undefined}
          draggable="false"
        >
          <span class="nav-tab-hit-area" aria-hidden="true"></span>
          <span class="tool-icon" aria-hidden="true"
            ><item.icon weight={toolActive ? 'fill' : 'regular'} /></span
          >
          {@render inboxBadge(item.label)}
        </a>
        <!-- eslint-enable svelte/no-navigation-without-resolve -->
      {/snippet}
      <Tooltip label={toolLabel(item)} side="right" {trigger} />
    {/each}
    <AccountSwitcher mode="compact" />
  </nav>
{:else}
  <nav class="desktop-tools" aria-label={i18n.t('nav.quickTools')}>
    <AccountSwitcher mode="desktop" />
    <div class="desktop-tool-actions">
      <AlertListButton mode="desktop" />
      {@render roomSwitcher('desktop-tool nav-tab-bottom', 'top')}
      {#each desktopTools as item (item.href)}
        {@const toolActive = isToolActive(item.href)}
        {#snippet trigger({ props }: { props: Record<string, unknown> })}
          <!-- eslint-disable svelte/no-navigation-without-resolve -- quick tool hrefs are built with resolve() -->
          <a
            {...props}
            class="quick-tool desktop-tool nav-tab nav-tab-bottom
            nav-tab-outlined selection-current selection-layer"
            href={item.href}
            onclick={(event) => {
              activateTool(event, item.href);
            }}
            aria-label={toolLabel(item)}
            aria-current={toolActive ? 'page' : undefined}
            draggable="false"
          >
            <span class="nav-tab-hit-area" aria-hidden="true"></span>
            <span class="tool-icon" aria-hidden="true"
              ><item.icon weight={toolActive ? 'fill' : 'regular'} /></span
            >
            {@render inboxBadge(item.label)}
          </a>
          <!-- eslint-enable svelte/no-navigation-without-resolve -->
        {/snippet}
        <Tooltip label={toolLabel(item)} {trigger} />
      {/each}
    </div>
  </nav>
{/if}

<style>
  .inbox-badge {
    align-items: center;
    display: flex;
    gap: var(--space-100);
    inset-block-start: 0;
    inset-inline-end: 0;
    pointer-events: none;
    position: absolute;
    z-index: 2;
  }

  .inbox-count,
  .inbox-dot {
    background: var(--crit-main);
    border-radius: var(--radii-pill);
    box-shadow: 0 0 0 2px var(--surface-container);
  }

  .inbox-count {
    color: var(--crit-on-main);
    font-size: var(--font-size-small);
    font-variant-numeric: tabular-nums;
    font-weight: var(--font-weight-medium);
    line-height: 1.1rem;
    padding-inline: var(--space-100);
    white-space: nowrap;
  }

  .inbox-dot {
    block-size: 0.5rem;
    inline-size: 0.5rem;
  }

  .quick-tool {
    position: relative;
  }

  .desktop-tools {
    align-items: center;
    background: var(--surface-container);
    border-inline-end: var(--border-width) solid var(--surface-container-line);
    border-top: var(--border-width) solid var(--surface-container-line);
    box-sizing: border-box;
    color: var(--surface-on-container);
    display: flex;
    flex: 0 0 calc(var(--sidebar-footer-height) + var(--edge-inset-bottom));
    justify-content: space-between;
    min-height: calc(var(--sidebar-footer-height) + var(--edge-inset-bottom));
    padding: 0 var(--space-300) var(--edge-inset-bottom);
  }

  .desktop-tool-actions {
    display: flex;
    gap: var(--space-300);
  }

  .compact-tools {
    align-items: center;
    background: var(--bg-container);
    border-inline-end: var(--border-width) solid var(--bg-container-line);
    box-sizing: border-box;
    color: var(--bg-on-container);
    display: flex;
    flex: 0 0 var(--navigation-rail-width);
    flex-direction: column;
    gap: var(--space-200);
    padding: var(--space-200) 0 var(--space-300);
    width: var(--navigation-rail-width);
  }

  .mobile-tools {
    background: var(--surface-container);
    border-radius: var(--radius) var(--radius) 0 0;
    border-top: var(--border-width) solid var(--surface-container-line);
    box-sizing: border-box;
    color: var(--surface-on-container);
    display: flex;
    min-height: calc(4.25rem + var(--edge-inset-bottom));
    padding: var(--space-100) 0 calc(var(--space-100) + var(--edge-inset-bottom));
    width: 100%;
  }

  @media (--compact-height) {
    .mobile-tools {
      min-height: calc(var(--control-height-large) + var(--edge-inset-bottom));
      padding-block: 0 var(--edge-inset-bottom);
    }
  }

  .mobile-tools-row {
    align-items: center;
    container-type: inline-size;
    display: grid;
    flex: 1;
    grid-template-columns: repeat(var(--mobile-slot-count), minmax(0, 1fr));
    min-width: 0;
    position: relative;
  }

  .mobile-tools-row::before {
    background: var(--primary-container);
    border-radius: var(--radius-pill);
    content: '';
    height: var(--control-height-large);
    inset-inline-start: 0;
    opacity: 0;
    pointer-events: none;
    position: absolute;
    top: 50%;
    translate: calc(
        (var(--mobile-selected-index) + 0.5) * 100cqi / var(--mobile-slot-count) - 50%
      ) -50%;
    width: min(
      calc(var(--control-height-large) + var(--space-400)),
      calc(100cqi / var(--mobile-slot-count) - var(--space-200))
    );
    z-index: 0;
  }

  .mobile-tools.selection-active .mobile-tools-row::before {
    opacity: 1;
  }

  .mobile-tool-slot {
    align-items: center;
    display: flex;
    justify-content: center;
    min-width: 0;
    position: relative;
    z-index: 1;
  }

  @media (prefers-reduced-motion: no-preference) {
    .mobile-tools-row::before {
      transition:
        translate var(--duration-fast) var(--ease-smooth-out),
        opacity var(--motion-normal) var(--motion-easing-standard);
    }
  }
</style>
