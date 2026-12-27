<script lang="ts">
  import { redact } from '#lib/privacy/redact.js';
  import { i18n } from '#lib/i18n.js';
  import ColumnsIcon from 'phosphor-svelte/lib/ColumnsIcon';
  import RowsIcon from 'phosphor-svelte/lib/RowsIcon';
  import type { RoomCallLayoutState } from '../room/room-call-layout.svelte.js';
  import BrowserIcon from 'phosphor-svelte/lib/BrowserIcon';
  import BrowsersIcon from 'phosphor-svelte/lib/BrowsersIcon';
  import LockIcon from 'phosphor-svelte/lib/LockSimpleIcon';
  import MicrophoneSlashIcon from 'phosphor-svelte/lib/MicrophoneSlashIcon';
  import MonitorArrowUpIcon from 'phosphor-svelte/lib/MonitorArrowUpIcon';
  import MonitorIcon from 'phosphor-svelte/lib/MonitorIcon';
  import SpeakerSlashIcon from 'phosphor-svelte/lib/SpeakerSlashIcon';
  import SquaresFourIcon from 'phosphor-svelte/lib/SquaresFourIcon';
  import TimerIcon from 'phosphor-svelte/lib/TimerIcon';
  import UserPlusIcon from 'phosphor-svelte/lib/UserPlusIcon';
  import UsersIcon from 'phosphor-svelte/lib/UsersIcon';
  import WarningCircleIcon from 'phosphor-svelte/lib/WarningCircleIcon';
  import { onDestroy, onMount } from 'svelte';
  import type { MemberView } from '#src/generated/protocol';

  import { reportTarget } from '#lib/deployment/links.js';
  import { reportProblem as openProblemReport } from '#lib/features/feedback/report-problem.svelte.js';
  import { memberIdentity, type MemberIdentity } from '#lib/features/room/members/members.js';
  import { buildCallDiagnostics } from '#lib/observability/diagnostics-bundle.js';
  import { copyText } from '#lib/platform/clipboard.js';
  import { toasts } from '#lib/ui/toasts.svelte.js';
  import { formatClockDuration } from '#lib/ui/clock-duration.js';
  import Avatar from '#lib/ui/primitives/Avatar.svelte';
  import Alert from '#lib/ui/primitives/Alert.svelte';
  import Button from '#lib/ui/primitives/Button.svelte';
  import EmptyState from '#lib/ui/primitives/EmptyState.svelte';
  import IconButton from '#lib/ui/primitives/IconButton.svelte';
  import Spinner from '#lib/ui/primitives/Spinner.svelte';
  import Tooltip from '#lib/ui/primitives/Tooltip.svelte';

  import CallControls from './CallControls.svelte';
  import CallReactionPicker from './CallReactionPicker.svelte';
  import CallEndAction from './CallEndAction.svelte';
  import CallEndNotice from './CallEndNotice.svelte';
  import { preferences } from '#lib/settings/preferences.svelte.js';
  import { electronBridge } from '#lib/platform/electron.js';
  import CallModeDebug from './CallModeDebug.svelte';
  import CallPlayback from './CallPlayback.svelte';
  import CallParticipantTile from './CallParticipantTile.svelte';
  import CallTileGrid from './CallTileGrid.svelte';
  import {
    callTiles,
    presentParticipants,
    GRID_GAP_PX,
    sizeCallGrid,
    featuredTiles,
    togglePin,
    type CallTile,
  } from './call-layout';
  import type { CallSession } from './call-session.svelte.js';
  import { collectCallSnapshot } from './call-snapshot';
  import { callFailureKey, callStatusKey } from './call-status';
  import { callFullscreen } from './call-fullscreen.svelte.js';

  interface Props {
    roomLayout?: RoomCallLayoutState;
    session: CallSession;
    members: readonly MemberView[];
    onInvite?: () => void;
    onOpenSettings?: (event: MouseEvent) => void;
  }

  let { session, members, onInvite, onOpenSettings, roomLayout }: Props = $props();
  const participantStripId = $props.id();

  const CHROME_IDLE_MS = 3500;

  let statusLabel = $derived(
    i18n.t(
      callStatusKey({
        lifecycle: session.lifecycle,
        connection: session.transport.connection,
        mediaReady: session.mediaReady,
      })
    )
  );

  let backendUnreachable = $derived((session.transport.unreachableBackends?.length ?? 0) > 0);

  let byIdentity = $derived(
    new Map(session.members.map((member) => [member.identity, member.user_id]))
  );

  function profileOf(identity: string): MemberIdentity {
    return memberIdentity(members, byIdentity.get(identity) ?? identity);
  }

  let tileNames = $derived.by(() => {
    const identities = [...new Set(tiles.map((tile) => tile.participant.identity))];
    const names = new Map(identities.map((identity) => [identity, profileOf(identity).name]));
    const shared = (name: string) =>
      [...names.values()].filter((other) => other === name).length > 1;
    return new Map(
      identities.map((identity) => {
        const name = names.get(identity) ?? redact(identity);
        if (!shared(name)) return [identity, name];
        const local = tiles.some(
          (tile) => tile.participant.identity === identity && tile.participant.local === true
        );
        const device = local
          ? i18n.t('call.thisDevice')
          : redact(
              session.members.find((member) => member.identity === identity)?.device_id ?? identity
            );
        return [identity, i18n.t('call.nameOnDevice', { name, device })];
      })
    );
  });

  let busy = $derived(
    session.lifecycle === 'joining' ||
      session.lifecycle === 'connecting' ||
      session.lifecycle === 'reconnecting'
  );
  let ready = $derived(session.mediaReady && session.lifecycle === 'active');
  let health = $derived(
    session.failure
      ? 'failed'
      : session.lifecycle === 'active' && session.transport.connection === 'reconnecting'
        ? 'reconnecting'
        : 'live'
  );
  let reactionsOpen = $state(false);
  let reactionsAnchor = $state<HTMLElement | null>(null);
  let endOverlayOpen = $state(false);
  let moderationOverlayCount = $state(0);
  let participantsCollapsed = $state(false);
  let settled = $derived(
    ready &&
      health === 'live' &&
      session.deviceError === null &&
      session.endStatus !== 'sending' &&
      session.endStatus !== 'failed' &&
      !endOverlayOpen &&
      !reactionsOpen &&
      moderationOverlayCount === 0
  );

  let tiles = $derived(
    callTiles(
      presentParticipants(session.transport, session.members),
      session.watchedScreenShareIds
    )
  );
  let others = $derived(
    tiles.filter((tile) => tile.source === 'camera' && !tile.participant.local).length
  );
  let failed = $derived(session.failure !== null);
  let alone = $derived(ready && tiles.length === 1 && tiles[0].participant.local === true);

  let pinned = $derived(session.layout.pinned);
  let gridForced = $derived(session.layout.gridForced);
  let featured = $derived(pinned === null && gridForced ? [] : featuredTiles(tiles, pinned));
  let spotlight = $derived(featured.length > 0);
  let strip = $derived(spotlight ? tiles.filter((tile) => !featured.includes(tile)) : []);
  let hiddenSpeakers = $derived(
    participantsCollapsed
      ? strip.filter(
          (tile) =>
            tile.source === 'camera' &&
            tile.participant.speaking === true &&
            tile.participant.microphone?.muted === false
        )
      : []
  );
  let canSpotlight = $derived(
    featured.length > 0 || tiles.some((tile) => tile.source === 'screen' && tile.watching)
  );

  let watching = $derived(tiles.some((tile) => tile.watching));
  let nativeVideo = $derived(session.localVideo !== undefined || session.remoteVideo !== undefined);
  let reserveSpeakerRow = $derived(nativeVideo && participantsCollapsed && strip.length > 0);
  let singleShare = $derived(featured.length === 1 && featured[0].watching);
  let focusedShare = $derived(singleShare && !featured[0].participant.local);
  let floating = $derived(!nativeVideo && singleShare);

  let noticeHeight = $state(0);
  let dockHeight = $state(0);
  let topHeight = $state(0);
  let featuredWidth = $state(0);

  function pin(tile: CallTile): void {
    session.layout = togglePin(tiles, featured, tile);
  }

  function toggleLayout(): void {
    session.layout = spotlight ? { pinned: null, gridForced: true } : { pinned, gridForced: false };
  }

  let now = $state(Date.now());
  $effect(() => {
    if (session.startedAt === null) return;
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  const DEVICE_ERROR_KEY = {
    microphone: 'call.microphoneUnavailable',
    camera: 'call.cameraUnavailable',
    screen: 'call.screenShareUnavailable',
    screenAudio:
      electronBridge()?.platform === 'darwin'
        ? 'call.screenAudioUnavailableMac'
        : 'call.screenAudioUnavailable',
  } as const;

  let stage = $state<HTMLElement>();
  let top = $state<HTMLElement>();
  const fullscreen = callFullscreen(
    () => stage,
    () => nativeVideo
  );

  let chromeVisible = $derived.by(() => {
    void settled;
    return true;
  });
  let chromeHeld = $state(false);
  let idleTimer: ReturnType<typeof setTimeout> | undefined;
  let pressRevealedChrome = false;

  function wake(): void {
    chromeVisible = true;
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      if (settled && !chromeHeld) chromeVisible = false;
    }, CHROME_IDLE_MS);
  }

  function rest(): void {
    clearTimeout(idleTimer);
    if (settled && !chromeHeld) chromeVisible = false;
  }

  function updateModerationOverlay(open: boolean): void {
    moderationOverlayCount += open ? 1 : -1;
    if (!open && stage?.isConnected) wake();
  }

  function trackOverflow(node: HTMLElement) {
    let frame = 0;
    const observer = new ResizeObserver(() => {
      if (frame || node.hidden) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        node.dataset.overflow = String(
          node.scrollHeight > node.clientHeight + 1 || node.scrollWidth > node.clientWidth + 1
        );
      });
    });
    observer.observe(node);
    return () => {
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }

  function openCallSettings(event: MouseEvent): void {
    fullscreen.exit();
    onOpenSettings?.(event);
  }

  const canReport = reportTarget() !== null;

  async function callDiagnostics(): Promise<string> {
    const snapshot = await collectCallSnapshot(session);
    return buildCallDiagnostics({ ...snapshot, video: undefined });
  }

  async function reportProblem(): Promise<void> {
    const diagnostics = await callDiagnostics();
    fullscreen.exit();
    await openProblemReport(`Call diagnostics:\n\`\`\`json\n${diagnostics}\n\`\`\``);
  }

  async function copyDiagnostics(): Promise<void> {
    try {
      await copyText(await callDiagnostics());
      toasts.info(i18n.t('common.copied'));
    } catch {
      toasts.error(i18n.t('errors.actionFailed'));
    }
  }

  onDestroy(() => clearTimeout(idleTimer));

  onMount(() => {
    session.views += 1;
    return () => {
      session.views -= 1;
    };
  });
</script>

<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<section
  class={[
    'stage',
    {
      watching,
      'web-share': watching && !nativeVideo,
      'focused-share': focusedShare,
      floating,
      resting: !chromeVisible,
      expanded: fullscreen.expanded,
    },
  ]}
  aria-label={i18n.t('call.title')}
  bind:this={stage}
  style:--dock-height={(watching || chromeVisible) &&
  (roomLayout || busy || watching || nativeVideo)
    ? `${failed ? 0 : dockHeight}px`
    : undefined}
  style:--overlay-dock-inset={floating || (chromeVisible && !roomLayout && !busy && !watching)
    ? `max(0px, ${dockHeight}px - var(--space-300))`
    : undefined}
  style:--top-height="{topHeight}px"
  onpointermove={wake}
  onpointerdowncapture={() => {
    pressRevealedChrome = !chromeVisible;
    wake();
  }}
  onclickcapture={(event) => {
    if (!pressRevealedChrome || event.detail === 0) return;
    if (event.target instanceof Element && event.target.closest('.chrome')) {
      event.preventDefault();
      event.stopPropagation();
    }
  }}
  onpointerleave={(event) => {
    if (event.pointerType === 'mouse') rest();
  }}
  onkeydown={wake}
  onfocusin={(event) => {
    chromeHeld = (event.target as HTMLElement).matches(':focus-visible');
    wake();
  }}
  onfocusout={() => (chromeHeld = false)}
>
  <header
    class="top chrome"
    data-native-video-cover
    bind:this={top}
    bind:clientHeight={topHeight}
    style:--focused-share-width={focusedShare ? `${featuredWidth}px` : undefined}
  >
    <div class="top-center">
      <p class="status" role="status">
        {#if busy}
          <Spinner small />
        {:else}
          <span class="live-dot {health}"></span>
        {/if}
        <span>{statusLabel}</span>
        {#if session.startedAt !== null && !failed}
          {@const startedAt = session.startedAt}
          {@const durationLabel = i18n.t('call.duration')}
          <Tooltip label={durationLabel}>
            {#snippet trigger({ props })}
              <span {...props} class="meta">
                <TimerIcon aria-hidden="true" weight="bold" />
                <span class="screen-reader-only">{durationLabel}</span>
                {formatClockDuration(Math.max(0, Math.floor((now - startedAt) / 1000)))}
              </span>
            {/snippet}
          </Tooltip>
        {/if}
        {#if ready && others > 0}
          {@const othersLabel = i18n.t('call.others', { count: others })}
          <Tooltip label={othersLabel}>
            {#snippet trigger({ props })}
              <span {...props} class="meta">
                <UsersIcon aria-hidden="true" weight="bold" />
                {others}
                <span class="screen-reader-only">{othersLabel}</span>
              </span>
            {/snippet}
          </Tooltip>
        {/if}
        {#if session.encryptsMedia && !failed}
          {@const encryptedLabel = i18n.t('call.encrypted')}
          <Tooltip label={encryptedLabel}>
            {#snippet trigger({ props })}
              <span {...props} class="encrypted">
                <LockIcon aria-hidden="true" weight="bold" />
                <span class="screen-reader-only">{encryptedLabel}</span>
              </span>
            {/snippet}
          </Tooltip>
        {/if}
      </p>
      <div class="top-actions">
        {#if !failed && strip.length > 0}
          {@const label = i18n.t(
            participantsCollapsed ? 'call.expandParticipants' : 'call.collapseParticipants'
          )}
          <Tooltip {label}>
            {#snippet trigger({ props })}
              <IconButton
                {...props}
                variant="secondary"
                size="small"
                {label}
                aria-expanded={!participantsCollapsed}
                aria-controls={participantStripId}
                onclick={() => (participantsCollapsed = !participantsCollapsed)}
              >
                <UsersIcon weight={participantsCollapsed ? 'regular' : 'fill'} />
              </IconButton>
            {/snippet}
          </Tooltip>
        {/if}
        {#if canSpotlight}
          <IconButton
            variant="secondary"
            size="small"
            label={i18n.t(spotlight ? 'call.gridView' : 'call.focusView')}
            onclick={toggleLayout}
          >
            {#if spotlight}
              <SquaresFourIcon weight="fill" />
            {:else}
              <MonitorIcon weight="fill" />
            {/if}
          </IconButton>
        {/if}
        {#if roomLayout && !fullscreen.active}
          {@const label = i18n.t(
            roomLayout.horizontal
              ? 'call.stackChat'
              : roomLayout.wide
                ? 'call.chatBeside'
                : 'call.chatBesideUnavailable'
          )}
          <Tooltip {label}>
            {#snippet trigger({ props })}
              <IconButton
                {...props}
                variant="secondary"
                size="small"
                {label}
                aria-disabled={!roomLayout.horizontal && !roomLayout.wide}
                onclick={() => roomLayout?.toggle()}
              >
                {#if roomLayout.horizontal}<RowsIcon weight="bold" />{:else}<ColumnsIcon
                    weight="bold"
                  />{/if}
              </IconButton>
            {/snippet}
          </Tooltip>
        {/if}
        {#if fullscreen.available}
          {@const label = i18n.t(
            fullscreen.active ? 'call.restoreCallView' : 'call.expandCallView'
          )}
          <IconButton
            variant="secondary"
            size="small"
            {label}
            title={label}
            onclick={fullscreen.toggle}
          >
            {#if fullscreen.active}
              <BrowsersIcon weight="bold" />
            {:else}
              <BrowserIcon weight="bold" />
            {/if}
          </IconButton>
        {/if}
      </div>
    </div>
  </header>

  {#if !failed}
    <div class="dock chrome" data-native-video-cover bind:clientHeight={dockHeight}>
      <CallControls
        microphoneEnabled={session.microphoneEnabled && !session.deafened}
        pushToTalk={session.inputMode === 'push-to-talk'}
        onPushToTalk={(held, source) => void session.setTalking(held, source)}
        cameraEnabled={session.transport.cameraEnabled}
        screenShareEnabled={session.transport.screenShareEnabled}
        deafened={session.deafened}
        {ready}
        canScreenShare={session.canScreenShare}
        onToggleMicrophone={() => void session.toggleMicrophone()}
        onToggleCamera={() => void session.setCameraEnabled(!session.transport.cameraEnabled)}
        onToggleScreenShare={() => void session.toggleScreenShare()}
        onToggleDeafen={() => session.setDeafened(!session.deafened)}
        onSwitchDevice={session.canSwitchCamera
          ? undefined
          : (kind, deviceId) => void session.switchDevice(kind, deviceId)}
        onSwitchCamera={session.canSwitchCamera ? () => void session.switchCamera() : undefined}
        audioRoutes={session.audioRoutes}
        audioInputs={session.audioInputs}
        onOpenSettings={onOpenSettings ? openCallSettings : undefined}
        onOpenReactions={(event) => {
          reactionsAnchor = event.currentTarget as HTMLElement;
          reactionsOpen = true;
          session.customReactions.load().catch((error: unknown) => {
            console.warn('[sable call] custom reaction sounds unreadable', error);
          });
        }}
        onReportProblem={canReport ? () => void reportProblem() : undefined}
      >
        {#snippet action()}
          <CallEndAction {session} onOverlayChange={(open) => (endOverlayOpen = open)} />
        {/snippet}
      </CallControls>
      <CallReactionPicker bind:open={reactionsOpen} anchor={reactionsAnchor} {session} />
      {#if busy}
        <p class="securing">{i18n.t('call.controlsLocked')}</p>
      {/if}
    </div>
  {/if}

  <div class="notices" bind:clientHeight={noticeHeight}>
    <CallEndNotice {session} />
    {#if session.moderationError}
      <Alert variant="critical" role="alert">
        {i18n.t(
          session.moderationError === 'gone'
            ? 'call.moderationGone'
            : session.moderationError === 'unavailable'
              ? 'call.moderationUnavailable'
              : 'call.moderationFailed'
        )}
      </Alert>
    {/if}
    {#if session.desktopShortcutStatus === 'error'}
      <Alert variant="warning" class="notice">
        <p>{i18n.t('call.desktopShortcutsUnavailable')}</p>
        <div class="notice-actions">
          <Button variant="ghost" onclick={() => (session.desktopShortcutStatus = 'inactive')}>
            {i18n.t('common.dismiss')}
          </Button>
        </div>
      </Alert>
    {/if}
    {#if session.listenOnly}
      <Alert variant="warning" class="notice">
        <p>{i18n.t('call.listenOnly')}</p>
      </Alert>
    {/if}
    {#if backendUnreachable}
      <Alert variant="warning" class="notice">
        <p>{i18n.t('call.backendUnreachable')}</p>
      </Alert>
    {/if}
    {#if session.deviceError}
      <Alert variant="critical" class="notice" role="alert">
        <WarningCircleIcon aria-hidden="true" weight="fill" />
        <p>{i18n.t(DEVICE_ERROR_KEY[session.deviceError])}</p>
        <div class="notice-actions">
          <Button variant="ghost" onclick={() => session.clearDeviceError()}>
            {i18n.t('common.dismiss')}
          </Button>
          {#if onOpenSettings}
            <Button
              variant="primary"
              onclick={(event: MouseEvent) => {
                session.clearDeviceError();
                openCallSettings(event);
              }}
            >
              {i18n.t('call.openSettings')}
            </Button>
          {/if}
        </div>
      </Alert>
    {/if}
    <CallPlayback rooms={session.rooms} telemetry={session.telemetry} />
  </div>

  {#if preferences.developerTools && preferences.callDebugOverlay}
    <CallModeDebug overlay />
  {/if}

  <div
    class={['media', { 'with-notice': noticeHeight > 0 }]}
    style:--notice-height="{noticeHeight}px"
  >
    {#if session.failure}
      {@const failure = session.failure}
      <div class="failed" role="alert">
        <EmptyState title={i18n.t('call.failed')} description={i18n.t(callFailureKey(failure))}>
          {#snippet actions()}
            {#if failure !== 'busy'}
              <Button variant="primary" onclick={() => void session.retry()}>
                {i18n.t('common.tryAgain')}
              </Button>
            {/if}
            <Button variant="secondary" onclick={() => session.clearFailure()}>
              {i18n.t('call.leave')}
            </Button>
            <div class="failed-help">
              <Button variant="ghost" size="small" onclick={() => void copyDiagnostics()}>
                {i18n.t('call.copyDiagnostics')}
              </Button>
              {#if canReport}
                <Button variant="ghost" size="small" onclick={() => void reportProblem()}>
                  {i18n.t('call.reportProblem')}
                </Button>
              {/if}
            </div>
          {/snippet}
        </EmptyState>
      </div>
    {:else if tiles.length === 0}
      <p class="empty">{i18n.t('call.noParticipants')}</p>
    {:else if spotlight}
      <div class="focus" class:native-speakers={reserveSpeakerRow}>
        <ul
          class={['featured', { several: featured.length > 1 }]}
          bind:clientWidth={featuredWidth}
          {@attach (node) =>
            featured.length > 1 ? sizeCallGrid(node, featured.length) : undefined}
          style:--grid-gap="{GRID_GAP_PX}px"
        >
          {#each featured as item (item.key)}
            {@render tile(item, true)}
          {/each}
        </ul>
        {#if hiddenSpeakers.length > 0 || reserveSpeakerRow}
          <ul
            class="speakers"
            aria-label={i18n.t('call.activeSpeakers')}
            aria-hidden={hiddenSpeakers.length === 0}
          >
            {#each hiddenSpeakers as item (item.key)}
              {@const profile = profileOf(item.participant.identity)}
              <li>
                <Avatar src={profile.avatar} name={profile.name} id={profile.userId} size="tiny" />
                <span class="speaker-name"
                  >{tileNames.get(item.participant.identity) ?? profile.name}</span
                >
              </li>
            {/each}
          </ul>
        {/if}
        {#if strip.length > 0}
          <ul
            id={participantStripId}
            class="strip"
            hidden={participantsCollapsed}
            aria-label={i18n.t('call.participants', { count: strip.length })}
            {@attach trackOverflow}
          >
            {#each strip as item (item.key)}
              {@render tile(item, false)}
            {/each}
          </ul>
        {/if}
      </div>
    {:else}
      <CallTileGrid {alone} count={tiles.length}>
        {#each tiles as item (item.key)}
          {@render tile(item, false)}
        {/each}
        {#if alone}
          <li class="waiting">
            <p>{i18n.t('call.noParticipants')}</p>
            {#if onInvite}
              <Button variant="secondary" onclick={onInvite}>
                <UserPlusIcon aria-hidden="true" weight="bold" />
                {i18n.t('common.invitePeople')}
              </Button>
            {/if}
          </li>
        {/if}
      </CallTileGrid>
    {/if}
  </div>

  {#if !chromeVisible && (!session.transport.microphoneEnabled || session.deafened || session.transport.screenShareEnabled)}
    <div class="indicators" aria-hidden="true">
      {#if !session.transport.microphoneEnabled}
        <span class="indicator off"><MicrophoneSlashIcon weight="fill" /></span>
      {/if}
      {#if session.deafened}
        <span class="indicator off"><SpeakerSlashIcon weight="fill" /></span>
      {/if}
      {#if session.transport.screenShareEnabled}
        <span class="indicator live"><MonitorArrowUpIcon weight="fill" /></span>
      {/if}
    </div>
  {/if}
</section>

{#snippet tile(item: CallTile, large: boolean)}
  {@const profile = profileOf(item.participant.identity)}
  {@const screenShare = item.participant.screenShare}
  <CallParticipantTile
    participant={item.participant}
    source={item.source}
    room={session.roomFor(item.participant.backendId)}
    localVideo={item.participant.local ? session.localVideo : undefined}
    remoteVideo={item.participant.local ? undefined : session.remoteVideo}
    name={tileNames.get(item.participant.identity) ?? profile.name}
    userId={profile.userId}
    avatar={profile.avatar}
    onModerate={session.participantControl(item.participant)}
    onModerationOverlayChange={updateModerationOverlay}
    moderationPending={session.moderationPending}
    featured={large}
    shareToolbar={large && focusedShare ? top : undefined}
    pinned={featured.length === 1 && featured[0].key === item.key}
    onPin={tiles.length > 1 && (item.source === 'camera' || item.watching)
      ? () => pin(item)
      : undefined}
    watchingScreen={item.watching}
    unverified={session.members.some(
      (member) => member.identity === item.participant.identity && member.unverified_device
    )}
    deafened={item.participant.local
      ? session.deafened
      : session.members.some(
          (member) => member.identity === item.participant.identity && member.deafened
        )}
    reaction={session.reactions.get(item.participant.identity)}
    onWatchScreen={item.source === 'screen' && !item.participant.local && screenShare
      ? () => session.toggleWatchScreenShare(screenShare.id)
      : undefined}
  />
{/snippet}

<style>
  :global(body:has(> .stage.expanded, > .tile.expanded)) {
    overflow: hidden;
  }

  .stage {
    background: var(--surface-container);
    box-sizing: border-box;
    color: var(--surface-on-container);
    display: flex;
    flex: 1;
    flex-direction: column;
    min-height: 0;
    min-width: 0;
    overflow: hidden;
    position: relative;
  }

  .stage.watching {
    container: call-stage / size;
  }

  .stage.resting {
    cursor: none;
  }

  .stage.expanded {
    inset: 0;
    padding: var(--safe-top) var(--safe-right) var(--safe-bottom) var(--safe-left);
    position: fixed;
    z-index: var(--layer-overlay);
  }

  .chrome {
    transition:
      opacity var(--motion-slow) var(--motion-easing-emphasized),
      translate var(--motion-slow) var(--motion-easing-emphasized);
  }

  .resting .chrome,
  .resting :global(.tile .actions:not(:has(:focus-visible))),
  .resting :global(.tile .tag) {
    opacity: 0;
    pointer-events: none;
  }

  .top {
    align-items: center;
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
    inset: 0 0 auto;
    justify-content: space-between;
    padding: var(--space-200) var(--space-300);
    pointer-events: none;
    position: absolute;
    z-index: 2;
  }

  .expanded .top {
    inset: var(--safe-top) var(--safe-right) auto var(--safe-left);
  }

  .top-center > *,
  .top > :global(:where(.header-tools) button) {
    pointer-events: auto;
  }

  .status {
    align-items: center;
    background: var(--bg-container);
    border: var(--border-width) solid var(--bg-container-line);
    border-radius: var(--radii-pill);
    color: var(--bg-on-container);
    display: inline-flex;
    font-size: var(--font-size-small);
    font-weight: var(--font-weight-medium);
    gap: var(--space-150);
    margin: 0;
    padding: var(--space-100) var(--space-300);
  }

  .meta {
    align-items: center;
    border-inline-start: var(--border-width) solid var(--bg-container-line);
    color: var(--surface-var-on-container);
    display: inline-flex;
    font-variant-numeric: tabular-nums;
    gap: var(--space-100);
    padding-inline-start: var(--space-150);
  }

  .live-dot {
    background: var(--success-main);
    block-size: 0.5rem;
    border-radius: var(--radii-pill);
    box-shadow: 0 0 0 0.1875rem color-mix(in srgb, var(--success-main) 28%, transparent);
    inline-size: 0.5rem;
  }

  .live-dot.reconnecting {
    background: var(--warn-main);
    box-shadow: 0 0 0 0.1875rem color-mix(in srgb, var(--warn-main) 28%, transparent);
  }

  .live-dot.failed {
    background: var(--crit-main);
    box-shadow: 0 0 0 0.1875rem color-mix(in srgb, var(--crit-main) 28%, transparent);
  }

  .encrypted {
    color: var(--success-main);
    display: inline-flex;
  }

  .top-actions {
    display: flex;
    gap: var(--space-100);
  }

  .notices {
    align-items: center;
    display: flex;
    flex-direction: column;
    gap: var(--space-200);
    inset: var(--top-height) var(--space-300) auto;
    max-height: max(0px, calc(100% - var(--top-height) - var(--dock-height, 0px)));
    overflow-y: auto;
    position: absolute;
    z-index: 3;
  }

  .notices > :global(*) {
    pointer-events: auto;
  }

  .notices :global(.notice) {
    align-items: center;
    box-shadow: var(--shadow-float);
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
    max-inline-size: min(34rem, 100%);
    padding: var(--space-200) var(--space-200) var(--space-200) var(--space-300);
  }

  .notices :global(.notice > svg) {
    flex: none;
    height: var(--size-x400);
    width: var(--size-x400);
  }

  .notices :global(.notice p) {
    flex: 1 1 12rem;
    font-size: var(--font-size-small);
  }

  .notice-actions {
    display: flex;
    gap: var(--space-100);
    margin-inline-start: auto;
  }

  .media {
    box-sizing: border-box;
    container-type: size;
    display: flex;
    flex: 1;
    min-height: 0;
    padding: var(--top-height) var(--space-300) var(--dock-height, var(--space-300));
  }

  .media.with-notice {
    padding-block-start: calc(var(--top-height) + var(--space-200) + var(--notice-height));
  }

  .floating .media {
    padding-block-end: var(--space-300);
  }

  .floating .media:not(.with-notice),
  .resting:not(.watching) .media:not(.with-notice) {
    padding-block-start: var(--space-300);
  }

  .top-center {
    display: contents;
  }

  :is(.floating, .focused-share) .top {
    gap: var(--space-100);
    justify-content: center;
    padding-block-start: var(--space-500);
  }

  .focused-share .top {
    --stop-watching-min: max-content;
  }

  .focused-share .top-center {
    align-items: center;
    display: flex;
    flex: none;
    flex-wrap: wrap;
    gap: var(--space-100);
    grid-area: center;
    justify-content: center;
    max-inline-size: 100%;
  }

  @container call-stage (width >= 30rem) {
    .focused-share .top {
      box-sizing: border-box;
      margin-inline-start: var(--space-300);
      max-inline-size: var(--focused-share-width);
    }
  }

  @container call-stage (width < 30rem) {
    .focused-share .top {
      --stop-watching-min: 0px;

      display: grid;
      grid-template-areas: 'center center' 'stop share';
      grid-template-columns: minmax(0, 1fr) auto;
      padding-block-start: var(--space-200);
    }

    .floating.focused-share .media:not(.with-notice) .strip {
      --strip-top-clearance: max(0px, calc(var(--top-height) - var(--space-300)));
    }
  }

  :is(.floating, .focused-share) :is(.status, .top-actions) {
    backdrop-filter: blur(0.75rem);
    background: color-mix(in srgb, var(--bg-container) 88%, transparent);
    box-shadow: var(--shadow-float);
  }

  :is(.floating, .focused-share) .top-actions {
    border-radius: var(--radii-500);
    padding: var(--space-050);
  }

  .floating .media:not(.with-notice) .featured > :global(.tile:not(.expanded, :fullscreen)) {
    --tile-top-clearance: var(--top-height);
  }

  .web-share .media :global(.grid > .tile.screen),
  .web-share .featured.several > :global(.tile.screen) {
    aspect-ratio: 16 / 9;
    min-block-size: 9rem;
    min-inline-size: min(100%, 17rem);
  }

  .resting .chrome :global(*),
  .resting :global(.tile.with-header-tools > :is(.volume, .zoom-controls) *) {
    pointer-events: none;
  }

  .resting :global(.tile.with-header-tools > :is(.volume, .zoom-controls)) {
    opacity: 0;
    pointer-events: none;
  }

  .failed {
    display: flex;
    flex: 1;
  }

  .failed > :global(.empty-state) {
    flex: 1;
  }

  .failed-help {
    display: flex;
    flex-wrap: wrap;
    gap: var(--space-200);
    grid-column: 1 / -1;
    justify-content: center;
  }

  .empty {
    color: var(--surface-var-on-container);
    font-size: var(--font-size-small);
    margin: auto;
  }

  .waiting {
    align-items: center;
    display: flex;
    flex-direction: column;
    gap: var(--space-200);
  }

  .waiting p {
    color: var(--surface-var-on-container);
    font-size: var(--font-size-body);
    margin: 0;
  }

  .focus {
    display: flex;
    flex: 1;
    gap: var(--space-200);
    min-height: 0;
    min-width: 0;
    position: relative;
  }

  .speakers {
    display: flex;
    flex-direction: column;
    gap: var(--space-100);
    inset: auto var(--space-200) var(--space-200) auto;
    list-style: none;
    margin: 0;
    max-inline-size: min(14rem, 40%);
    padding: 0;
    pointer-events: none;
    position: absolute;
  }

  /* Native video paints over the WebView, so the speakers get their own row below it. */
  .focus.native-speakers {
    flex-direction: column;
  }

  .native-speakers .speakers {
    flex-direction: row;
    max-inline-size: none;
    min-block-size: var(--control-height-300);
    overflow: hidden;
    position: static;
  }

  .floating:not(.resting) .speakers {
    inset-block-end: max(var(--dock-height), var(--space-200));
  }

  .speakers li {
    align-items: center;
    backdrop-filter: blur(0.5rem);
    background: var(--call-tile-scrim);
    border-radius: var(--radii-pill);
    box-shadow: inset 0 0 0 0.125rem var(--success-main);
    color: var(--picker-white);
    display: flex;
    font-size: var(--font-size-small);
    font-weight: var(--font-weight-medium);
    gap: var(--space-100);
    padding-block: var(--space-050);
    padding-inline: var(--space-050) var(--space-200);
  }

  .speaker-name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .featured {
    display: flex;
    flex: 1;
    list-style: none;
    margin: 0;
    min-height: 0;
    min-width: 0;
    padding: 0;
  }

  .featured > :global(.tile) {
    flex: 1;
  }

  .featured.several {
    container-type: size;
    flex-wrap: wrap;
    gap: var(--grid-gap);
    place-content: center;
  }

  .web-share .media :global(.grid),
  .web-share .featured.several {
    align-content: safe center;
    align-items: center;
    overflow-y: auto;
  }

  .featured.several > :global(.tile) {
    aspect-ratio: 16 / 9;
    flex: none;
    inline-size: var(--wide-tile-width, 0);
  }

  .strip {
    display: flex;
    flex: 0 0 clamp(8rem, 20%, 15rem);
    flex-direction: column;
    gap: var(--space-200);
    list-style: none;
    margin: 0;
    margin-block-start: var(--strip-top-clearance, 0);
    min-height: 0;
    overflow-y: auto;
    padding: 0;
    scroll-snap-type: y proximity;
    scrollbar-width: thin;
  }

  .strip[hidden] {
    display: none;
  }

  .strip:global([data-overflow='true']) {
    mask-image: linear-gradient(to bottom, black calc(100% - var(--space-700)), transparent);
    padding-block-end: var(--space-700);
  }

  .strip > :global(.tile) {
    aspect-ratio: 16 / 9;
    flex: none;
    scroll-snap-align: start;
  }

  .web-share .strip > :global(.screen.video-on) {
    min-block-size: var(--strip-screen-height, var(--column-screen-height, 9rem));
  }

  @media (pointer: coarse) {
    .strip {
      --column-screen-height: 15rem;
    }
  }

  @container (aspect-ratio < 1.1) {
    .focus {
      flex-direction: column;
    }

    .focus:has(.strip:not([hidden])) {
      padding-block-end: var(--overlay-dock-inset, 0);
    }

    .strip {
      flex: 0 0 clamp(4.5rem, 22%, 8rem);
      flex-direction: row;
      margin-block-start: 0;
      overflow: auto hidden;
      scroll-snap-type: x proximity;
    }

    .strip:global([data-overflow='true']) {
      mask-image: linear-gradient(to right, black calc(100% - var(--space-800)), transparent);
      padding-block-end: 0;
      padding-inline-end: var(--space-800);
    }

    .web-share .strip:has(> :global(.screen.video-on)) {
      --strip-screen-height: 9rem;

      flex-basis: var(--strip-screen-height);
    }

    .strip > :global(.tile) {
      block-size: 100%;
    }
  }

  @container call-stage (height < 22rem) and (width < 34rem) {
    .web-share .focus {
      flex-direction: row;
    }

    .web-share .focus:has(.strip:not([hidden])) {
      padding-block-end: 0;
    }

    .web-share .strip {
      flex: 0 0 4.5rem;
      flex-direction: column;
      margin-block: var(--strip-top-clearance, 0) var(--overlay-dock-inset, 0);
      overflow: hidden auto;
      scroll-snap-type: y proximity;
    }

    .web-share .strip > :global(.tile) {
      block-size: auto;
    }

    .web-share .strip:global([data-overflow='true']) {
      mask-image: linear-gradient(to bottom, black calc(100% - var(--space-700)), transparent);
      padding-block-end: var(--space-700);
      padding-inline-end: 0;
    }

    .web-share .strip:has(> :global(.screen.video-on)) {
      --strip-screen-height: var(--column-screen-height, 9rem);

      flex-basis: 50%;
    }
  }

  .indicators {
    display: flex;
    gap: var(--space-100);
    inset: auto auto var(--space-300) var(--space-300);
    position: absolute;
    z-index: 2;
  }

  .indicator {
    align-items: center;
    border-radius: var(--radii-pill);
    display: inline-flex;
    height: var(--control-height-300);
    justify-content: center;
    width: var(--control-height-300);
  }

  .indicator :global(svg) {
    height: var(--size-x200);
    width: var(--size-x200);
  }

  .indicator.off {
    background: var(--crit-container);
    box-shadow: inset 0 0 0 var(--border-width) var(--crit-main);
    color: var(--crit-on-container);
  }

  .indicator.live {
    background: var(--primary-main);
    color: var(--primary-on-main);
  }

  .dock {
    align-items: center;
    container: call-dock / inline-size;
    display: flex;
    flex-direction: column;
    gap: var(--space-150);
    inset: auto 0 0;
    justify-content: center;
    padding: var(--space-300);
    pointer-events: none;
    position: absolute;
    z-index: 2;
  }

  .securing {
    color: var(--surface-var-on-container);
    font-size: var(--font-size-small);
    margin: 0;
    order: -1;
  }

  .expanded .dock {
    margin-block-end: var(--safe-bottom);
  }

  .dock > :global(*) {
    pointer-events: auto;
  }

  .resting .top {
    translate: 0 -0.5rem;
  }

  .resting .dock {
    translate: 0 0.5rem;
  }

  @supports not (color: color-mix(in srgb, black, white)) {
    .live-dot {
      box-shadow: 0 0 0 0.1875rem var(--success-main);
    }

    .live-dot.reconnecting {
      box-shadow: 0 0 0 0.1875rem var(--warn-main);
    }

    .live-dot.failed {
      box-shadow: 0 0 0 0.1875rem var(--crit-main);
    }
  }
</style>
