<script lang="ts">
  import { i18n } from '#lib/i18n.js';
  import { Portal } from 'bits-ui';
  import MicrophoneSlashIcon from 'phosphor-svelte/lib/MicrophoneSlashIcon';
  import CornersInIcon from 'phosphor-svelte/lib/CornersInIcon';
  import CornersOutIcon from 'phosphor-svelte/lib/CornersOutIcon';
  import MagnifyingGlassIcon from 'phosphor-svelte/lib/MagnifyingGlassIcon';
  import MonitorIcon from 'phosphor-svelte/lib/MonitorIcon';
  import PushPinIcon from 'phosphor-svelte/lib/PushPinIcon';
  import PushPinSlashIcon from 'phosphor-svelte/lib/PushPinSlashIcon';
  import ShieldWarningIcon from 'phosphor-svelte/lib/ShieldWarningIcon';
  import SpeakerHighIcon from 'phosphor-svelte/lib/SpeakerHighIcon';
  import SpeakerSlashIcon from 'phosphor-svelte/lib/SpeakerSlashIcon';
  import CellSignalLowIcon from 'phosphor-svelte/lib/CellSignalLowIcon';
  import CellSignalSlashIcon from 'phosphor-svelte/lib/CellSignalSlashIcon';
  import { tick, untrack } from 'svelte';
  import { on } from 'svelte/events';
  import type { Participant, Room as LivekitRoom } from 'livekit-client';
  import { Track } from 'livekit-client';

  import Avatar from '#lib/ui/primitives/Avatar.svelte';
  import Button from '#lib/ui/primitives/Button.svelte';
  import IconButton from '#lib/ui/primitives/IconButton.svelte';
  import ResponsivePopover from '#lib/ui/primitives/ResponsivePopover.svelte';
  import Slider from '#lib/ui/primitives/Slider.svelte';
  import Tooltip from '#lib/ui/primitives/Tooltip.svelte';
  import { preferences } from '#lib/settings/preferences.svelte.js';

  import { cameraVisible, type CallTileSource } from './call-layout';
  import CallStatsOverlay from './CallStatsOverlay.svelte';
  import CallParticipantActions from './CallParticipantActions.svelte';
  import ScreenShareZoom from './ScreenShareZoom.svelte';
  import type { CallModerationAction } from './call-moderation';
  import type {
    CallParticipant,
    CallRemoteVideoOverlay,
    CallVideoOverlay,
    CallVideoRect,
  } from './call-transport';
  import { nativeVideoSlot } from './native-video-overlay';
  import { callFullscreen } from './call-fullscreen.svelte.js';
  import {
    MAX_PARTICIPANT_VOLUME,
    participantVolume,
    screenVolumeKey,
    setParticipantVolume,
  } from './participant-volumes.svelte.js';

  interface Props {
    participant: CallParticipant;
    source: CallTileSource;
    room: LivekitRoom | undefined;
    localVideo?: CallVideoOverlay;
    remoteVideo?: CallRemoteVideoOverlay;
    name: string;
    userId: string;
    avatar: string | null;
    pinned?: boolean;
    featured?: boolean;
    shareToolbar?: HTMLElement;
    onPin?: () => void;
    watchingScreen?: boolean;
    onWatchScreen?: () => void;
    onVolumeChange?: (identity: string, volume: number) => void;
    onModerate?: (action: CallModerationAction) => void;
    onModerationOverlayChange?: (open: boolean) => void;
    moderationPending?: boolean;
    unverified?: boolean;
    deafened?: boolean;
    reaction?: string;
  }

  let {
    participant,
    source,
    room,
    localVideo,
    remoteVideo,
    name,
    userId,
    avatar,
    pinned = false,
    featured = false,
    shareToolbar,
    onPin,
    watchingScreen = false,
    onWatchScreen,
    onVolumeChange,
    onModerate,
    onModerationOverlayChange,
    moderationPending = false,
    unverified = false,
    deafened = false,
    reaction,
  }: Props = $props();

  function applyVolume(next: number): void {
    setParticipantVolume(volumeKey, next);
    if (!screen) onVolumeChange?.(participant.identity, next);
  }

  let screen = $derived(source === 'screen');
  let volumeKey = $derived(screen ? screenVolumeKey(userId) : userId);
  let adjustable = $derived(
    !participant.local &&
      (!screen || (watchingScreen && participant.screenShareAudio !== undefined))
  );
  let volumeLabel = $derived(
    screen ? i18n.t('call.screenVolume', { name }) : i18n.t('call.participantVolume', { name })
  );
  let videoOn = $derived(
    screen ? participant.local === true || watchingScreen : cameraVisible(participant)
  );
  let videoTrackId = $derived.by(() => {
    const published = screen ? participant.screenShare : participant.camera;
    return published?.subscribed || participant.local ? published?.id : undefined;
  });
  let muted = $derived(participant.microphone === undefined || participant.microphone.muted);
  let speaking = $derived(!screen && !muted && participant.speaking === true);
  let quality = $derived(participant.connectionQuality ?? 'unknown');
  let label = $derived(screen ? i18n.t('call.screenOf', { name }) : name);
  let volume = $derived(participantVolume(volumeKey));
  let volumeOpen = $state(false);
  let zoomOpen = $state(false);
  let revealed = $state(false);
  let element = $state<HTMLLIElement>();
  let actions = $state<HTMLElement>();
  let fullscreenHadFocus = false;
  const fullscreen = callFullscreen(
    () => element,
    () => remoteSlot !== undefined,
    () => {
      fullscreenHadFocus = fullscreenButton() === document.activeElement;
    }
  );
  let headerTools = $derived(fullscreen.active ? undefined : shareToolbar);

  function fullscreenButton(): HTMLButtonElement | undefined {
    return actions?.querySelector<HTMLButtonElement>('[data-fullscreen-toggle]') ?? undefined;
  }

  $effect.pre(() => {
    void fullscreen.active;
    const keepFocus =
      fullscreenHadFocus || untrack(() => fullscreenButton() === document.activeElement);
    fullscreenHadFocus = false;
    if (!keepFocus || !untrack(() => shareToolbar)) return;
    void tick().then(() => fullscreenButton()?.focus({ preventScroll: true }));
  });

  $effect(() => {
    if (videoOn) return;
    fullscreen.exit();
    zoomOpen = false;
  });

  function reveal(event: PointerEvent): void {
    if (event.pointerType !== 'touch') return;
    if (event.target instanceof Element && event.target.closest('button, input')) return;
    revealed = !revealed;
  }

  function openVolume(event: MouseEvent): void {
    if (!adjustable) return;
    event.preventDefault();
    zoomOpen = false;
    volumeOpen = true;
  }
  let unmutedVolume = 1;

  function toggleMute(): void {
    if (volume === 0) {
      applyVolume(unmutedVolume);
      return;
    }
    unmutedVolume = volume;
    applyVolume(0);
  }

  function dismissVolume(panel: HTMLElement) {
    const offPointer = on(
      document,
      'pointerdown',
      (event) => {
        const target = event.target;
        if (!(target instanceof Element)) return;
        if (panel.contains(target)) return;
        if (actions?.contains(target) && target.closest('[data-volume-toggle]')) return;
        volumeOpen = false;
      },
      { capture: true }
    );
    const offKey = on(document, 'keydown', (event) => {
      if (event.key === 'Escape') volumeOpen = false;
    });
    return () => {
      offPointer();
      offKey();
    };
  }

  let remoteIdentity = $derived(participant.identity);
  let remoteTrackId = $derived(
    participant.local ? undefined : (screen ? participant.screenShare : participant.camera)?.id
  );
  let remoteSlot = $derived.by(() => {
    const identity = remoteIdentity;
    const trackId = remoteTrackId;
    if (!remoteVideo || trackId === undefined) return undefined;
    return {
      place: (rect: CallVideoRect) => remoteVideo.place({ ...rect, identity, trackId }),
      clear: () => remoteVideo.clear(trackId),
    };
  });
  let canZoom = $derived(screen && videoOn && remoteSlot === undefined);

  function attachVideo(node: HTMLVideoElement) {
    if (videoTrackId === undefined) return;
    const identity = untrack(() => participant.identity);
    const trackSource = untrack(() => (screen ? Track.Source.ScreenShare : Track.Source.Camera));
    const owner: Participant | undefined = untrack(() => participant.local)
      ? room?.localParticipant
      : room?.remoteParticipants.get(identity);
    const track = owner?.getTrackPublication(trackSource)?.track;
    track?.attach(node);

    return () => {
      track?.detach(node);
    };
  }
</script>

<li
  class={[
    'tile',
    {
      speaking,
      screen,
      featured,
      revealed,
      audible: screen && adjustable,
      'video-on': videoOn,
      expanded: fullscreen.expanded,
      'with-header-tools': headerTools !== undefined,
      overlaid: videoOn && remoteSlot !== undefined,
    },
  ]}
  bind:this={element}
  onpointerup={reveal}
  oncontextmenu={openVolume}
>
  {#if videoOn && localVideo && !screen}
    <div class="video" {@attach nativeVideoSlot(localVideo)}></div>
  {:else if videoOn && remoteSlot}
    <div class="video" {@attach nativeVideoSlot(remoteSlot)}></div>
  {:else if canZoom}
    {#key participant.screenShare?.id}
      <ScreenShareZoom {attachVideo} controlsOpen={zoomOpen} />
    {/key}
  {:else if videoOn}
    <video
      class={['video', { mirrored: participant.local && !screen }]}
      autoplay
      muted
      playsinline
      {@attach attachVideo}
    ></video>
  {:else if screen}
    <div class="share-placeholder">
      <MonitorIcon aria-hidden="true" />
      <Tooltip {label}>
        {#snippet trigger({ props })}
          <p {...props} class="name">{label}</p>
        {/snippet}
      </Tooltip>
      {#if onWatchScreen}
        <Button
          variant="primary"
          size="small"
          aria-label={i18n.t('call.watchScreen', { name })}
          onclick={onWatchScreen}
        >
          {i18n.t('call.watch')}
        </Button>
      {/if}
    </div>
  {:else}
    <div class="placeholder">
      <Avatar src={avatar} {name} id={userId} size="large" />
    </div>
  {/if}

  {#snippet tileTools()}
    {#if screen && videoOn && onWatchScreen}
      <div class="stop-watching">
        <Button
          variant="ghost"
          size="small"
          class="tile-action"
          aria-label={i18n.t('call.stopWatchingScreen', { name })}
          onclick={onWatchScreen}
        >
          {i18n.t('call.stopWatching')}
        </Button>
      </div>
    {/if}

    <div class="actions" bind:this={actions}>
      {#if onModerate && !participant.local && !screen}
        <CallParticipantActions
          {name}
          {muted}
          busy={moderationPending}
          {onModerate}
          onOverlayChange={onModerationOverlayChange}
        />
      {/if}
      {#if onPin}
        <IconButton
          variant="ghost"
          size="small"
          class="tile-action"
          label={i18n.t(pinned ? 'call.unpin' : 'call.pin', { name: label })}
          aria-pressed={pinned}
          onclick={onPin}
        >
          {#if pinned}
            <PushPinSlashIcon />
          {:else}
            <PushPinIcon />
          {/if}
        </IconButton>
      {/if}
      {#if screen && videoOn && fullscreen.available}
        <IconButton
          variant="ghost"
          size="small"
          class="tile-action"
          label={i18n.t(fullscreen.active ? 'call.exitFullscreen' : 'call.fullscreen')}
          data-fullscreen-toggle
          onclick={fullscreen.toggle}
        >
          {#if fullscreen.active}
            <CornersInIcon />
          {:else}
            <CornersOutIcon />
          {/if}
        </IconButton>
      {/if}
      {#if canZoom}
        <IconButton
          variant="ghost"
          size="small"
          class="tile-action"
          label={i18n.t('call.screenZoom')}
          aria-expanded={zoomOpen}
          onclick={() => {
            zoomOpen = !zoomOpen;
            volumeOpen = false;
          }}
        >
          <MagnifyingGlassIcon weight="bold" />
        </IconButton>
      {/if}
      {#if adjustable}
        <IconButton
          variant="ghost"
          size="small"
          class="tile-action"
          label={volumeLabel}
          aria-expanded={volumeOpen}
          data-volume-toggle
          onclick={() => {
            volumeOpen = !volumeOpen;
            zoomOpen = false;
          }}
        >
          {#if volume === 0}
            <SpeakerSlashIcon />
          {:else}
            <SpeakerHighIcon />
          {/if}
        </IconButton>
      {/if}
    </div>
  {/snippet}
  {#if headerTools}
    <Portal to={headerTools}>
      <div class="header-tools">{@render tileTools()}</div>
    </Portal>
  {:else if screen && videoOn && remoteSlot}
    <div class="native-tools">{@render tileTools()}</div>
  {:else}
    {@render tileTools()}
  {/if}

  {#if reaction && !screen}
    <span class="reaction" role="img" aria-label={i18n.t('call.reacted', { name, reaction })}>
      {reaction}
    </span>
  {/if}

  {#if !screen || videoOn}
    <div class="tag">
      {#if screen}
        <MonitorIcon aria-hidden="true" weight="fill" />
      {:else if deafened}
        {@const deafenedLabel = i18n.t('call.deafened')}
        <Tooltip label={deafenedLabel}>
          {#snippet trigger({ props })}
            <span {...props} class="muted">
              <SpeakerSlashIcon aria-hidden="true" weight="fill" />
              <span class="screen-reader-only">{deafenedLabel}</span>
            </span>
          {/snippet}
        </Tooltip>
      {:else if muted && quality !== 'lost'}
        {@const mutedLabel = i18n.t('call.muted')}
        <Tooltip label={mutedLabel}>
          {#snippet trigger({ props })}
            <span {...props} class="muted">
              <MicrophoneSlashIcon aria-hidden="true" weight="fill" />
              <span class="screen-reader-only">{mutedLabel}</span>
            </span>
          {/snippet}
        </Tooltip>
      {/if}
      <span class="name">{label}</span>
      {#if unverified}
        {@const unverifiedLabel = i18n.t('call.unverifiedDevice')}
        <Tooltip label={unverifiedLabel}>
          {#snippet trigger({ props })}
            <span {...props} class="unverified">
              <ShieldWarningIcon aria-hidden="true" weight="fill" />
              <span class="screen-reader-only">{unverifiedLabel}</span>
            </span>
          {/snippet}
        </Tooltip>
      {/if}
      {#if quality === 'poor'}
        {@const qualityLabel = i18n.t('call.connectionPoor')}
        <Tooltip label={qualityLabel}>
          {#snippet trigger({ props })}
            <span {...props} class="quality">
              <CellSignalLowIcon aria-hidden="true" weight="fill" />
              <span class="screen-reader-only">{qualityLabel}</span>
            </span>
          {/snippet}
        </Tooltip>
      {:else if quality === 'lost'}
        {@const qualityLabel = i18n.t('call.connectionLost')}
        <Tooltip label={qualityLabel}>
          {#snippet trigger({ props })}
            <span {...props} class="quality lost">
              <CellSignalSlashIcon aria-hidden="true" weight="fill" />
              <span class="screen-reader-only">{qualityLabel}</span>
            </span>
          {/snippet}
        </Tooltip>
      {/if}
    </div>
  {/if}

  {#if screen && videoOn && room && videoTrackId !== undefined && preferences.developerTools && preferences.callStatsOverlay}
    <CallStatsOverlay
      {room}
      identity={participant.identity}
      local={participant.local === true}
      trackId={videoTrackId}
    />
  {/if}

  {#if volumeOpen && adjustable}
    {#snippet volumeControls()}
      <Slider
        min={0}
        max={MAX_PARTICIPANT_VOLUME}
        step={0.01}
        label={volumeLabel}
        value={volume}
        oninput={applyVolume}
      />
      <span class="reading">{Math.round(volume * 100)}%</span>
      <IconButton
        variant="ghost"
        size="small"
        label={i18n.t(volume === 0 ? 'call.unmuteParticipant' : 'call.muteParticipant', { name })}
        aria-pressed={volume === 0}
        onclick={toggleMute}
      >
        {#if volume === 0}
          <SpeakerSlashIcon />
        {:else}
          <SpeakerHighIcon />
        {/if}
      </IconButton>
    {/snippet}
    {#if screen && remoteSlot}
      <ResponsivePopover
        bind:open={volumeOpen}
        anchor={actions?.querySelector<HTMLElement>('[data-volume-toggle]') ?? null}
        label={volumeLabel}
        closeLabel={i18n.t('common.dismiss')}
      >
        <div class="volume detached">{@render volumeControls()}</div>
      </ResponsivePopover>
    {:else}
      <div class="volume" {@attach dismissVolume}>{@render volumeControls()}</div>
    {/if}
  {/if}
</li>

<style>
  .tile,
  .header-tools {
    --tile-scrim: color-mix(in srgb, var(--picker-black) 62%, transparent);
  }

  .tile {
    --tile-top-clearance: 0px;

    background: var(--surface-var-container);
    border-radius: var(--radii-400);
    box-sizing: border-box;
    color: var(--surface-var-on-container);
    container-type: size;
    overflow: hidden;
    position: relative;
  }

  .tile::after {
    border-radius: inherit;
    box-shadow: inset 0 0 0 0 var(--success-main);
    content: '';
    inset: 0;
    pointer-events: none;
    position: absolute;
    transition: box-shadow var(--motion-normal) var(--motion-easing-emphasized);
  }

  .tile.speaking.video-on::after {
    box-shadow:
      inset 0 0 0 0.1875rem var(--success-main),
      inset 0 0 0 0.3125rem color-mix(in srgb, var(--success-main) 30%, transparent);
  }

  .tile.video-on {
    background: var(--picker-black);
  }

  .tile:fullscreen {
    border-radius: 0;
  }

  .tile.expanded {
    border-radius: 0;
    inset: 0;
    padding: var(--safe-top) var(--safe-right) var(--safe-bottom) var(--safe-left);
    position: fixed;
    z-index: var(--layer-overlay);
  }

  .video {
    block-size: 100%;
    display: block;
    inline-size: 100%;
    object-fit: cover;
  }

  .screen .video {
    object-fit: contain;
  }

  .video.mirrored {
    transform: scaleX(-1);
  }

  .placeholder {
    align-items: center;
    block-size: 100%;
    display: flex;
    inline-size: 100%;
    justify-content: center;
  }

  .share-placeholder {
    align-items: center;
    block-size: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    gap: var(--space-100);
    justify-content: center;
    padding: var(--space-200);
  }

  .share-placeholder :global(svg) {
    block-size: var(--size-x500);
    flex: none;
    inline-size: var(--size-x500);
  }

  @container (height < 9rem) {
    .share-placeholder :global(svg) {
      display: none;
    }
  }

  .stop-watching {
    inset: calc(var(--tile-top-clearance, 0px) + var(--space-200)) auto auto var(--space-200);
    position: absolute;
  }

  .header-tools {
    display: contents;
  }

  .header-tools .stop-watching {
    flex: 1 0 0;
    grid-area: stop;
    justify-self: start;
    max-inline-size: 100%;
    min-inline-size: var(--stop-watching-min);
    order: -1;
    position: static;
  }

  .screen:has(:global(.screen-share-viewport)) {
    display: flex;
    flex-direction: column;
  }

  @container (width < 17rem) and (height >= 9rem) {
    .screen:not(.overlaid) > :is(.actions, .stop-watching, .volume),
    .screen:not(.overlaid) > :global(.zoom-controls) {
      inset: auto;
      margin: var(--space-100) var(--space-200) 0;
      position: relative;
      z-index: 1;
    }

    .screen:not(.overlaid) > .actions {
      flex-wrap: wrap;
      justify-content: flex-end;
      margin-block-start: calc(var(--tile-top-clearance) + var(--space-200));
      order: -2;
    }

    .screen:not(.overlaid) > .stop-watching {
      align-self: flex-start;
      order: -1;
    }
  }

  @media (pointer: coarse) {
    @container (width < 17rem) and (9rem <= height < 17rem) {
      .screen:not(.overlaid)
        > .actions:has(:global(.tile-action[aria-expanded='true']))
        > :global(.tile-action:not([aria-expanded='true'])) {
        display: none;
      }

      .screen:not(.overlaid) > .volume,
      .screen:not(.overlaid) > :global(.zoom-controls) {
        box-sizing: border-box;
        inline-size: auto;
        inset-block-start: calc(var(--tile-top-clearance, 0px) + var(--space-200));
        inset-inline: var(--space-200) calc(var(--space-300) + var(--target-hit));
        margin: 0;
        padding-block: 0;
        position: absolute;
      }
    }
  }

  @media (pointer: coarse) {
    @container (width <= 12rem) and (height >= 15rem) {
      .screen:not(.overlaid) > .volume {
        align-items: center;
        display: grid;
        grid-template-columns: 1fr auto;
        inset: auto;
        margin: var(--space-100) var(--space-200) 0;
        position: relative;
      }

      .volume > :global(.slider) {
        grid-column: 1 / -1;
      }
    }
  }

  .placeholder :global(.avatar-root) {
    --avatar-size: clamp(2.5rem, 36cqmin, 6rem);

    transition: box-shadow var(--motion-normal) var(--motion-easing-emphasized);
  }

  .featured .placeholder :global(.avatar-root) {
    --avatar-size: clamp(3rem, 30cqmin, 9rem);
  }

  .speaking:not(.video-on) .placeholder :global(.avatar-root) {
    box-shadow:
      0 0 0 0.1875rem var(--surface-var-container),
      0 0 0 0.375rem var(--success-main);
  }

  .reaction {
    font-size: var(--font-size-emoji-display);
    inset: var(--space-200) auto auto var(--space-200);
    line-height: 1;
    pointer-events: none;
    position: absolute;
  }

  @keyframes reaction-pop {
    from {
      opacity: 0;
      transform: scale(0.5);
    }
  }

  @media (prefers-reduced-motion: no-preference) {
    .reaction {
      animation: reaction-pop 200ms ease-out;
    }
  }

  .tag {
    align-items: center;
    backdrop-filter: blur(0.5rem);
    background: var(--tile-scrim);
    border-radius: var(--radii-300);
    box-sizing: border-box;
    color: var(--picker-white);
    display: flex;
    font-size: var(--font-size-small);
    font-weight: var(--font-weight-medium);
    gap: var(--space-100);
    inset: auto auto var(--space-200) var(--space-200);
    max-inline-size: calc(100% - var(--space-400));
    padding: var(--space-050) var(--space-200);
    position: absolute;
    transition: opacity var(--motion-slow) var(--motion-easing-emphasized);
  }

  .tag :global(svg) {
    flex: none;
    height: 0.875rem;
    width: 0.875rem;
  }

  .name {
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }

  .share-placeholder .name {
    font-size: var(--font-size-small);
    margin: 0;
    max-inline-size: 100%;
  }

  .overlaid {
    display: flex;
    flex-direction: column;
  }

  .native-tools {
    display: contents;
  }

  @container (width < 17rem) {
    .native-tools {
      align-items: center;
      display: flex;
      flex: none;
      gap: var(--space-100);
      overflow-x: auto;
      scrollbar-width: thin;
    }

    .native-tools .actions {
      flex: none;
      order: -1;
      position: static;
    }

    .native-tools .stop-watching {
      flex: none;
    }
  }

  .overlaid .video {
    block-size: auto;
    flex: 1;
    min-block-size: 0;
    order: 1;
  }

  .overlaid .stop-watching {
    min-block-size: calc(var(--control-height-300) + var(--space-200));
    padding: var(--space-100) var(--space-200);
    position: static;
  }

  .overlaid .tag {
    display: none;
  }

  .muted,
  .unverified {
    color: var(--crit-main);
    display: inline-flex;
    flex: none;
  }

  .quality {
    color: var(--warn-main);
    display: inline-flex;
    flex: none;
  }

  .quality.lost {
    color: var(--crit-main);
  }

  .actions {
    display: flex;
    gap: var(--space-100);
    inset: calc(var(--tile-top-clearance, 0px) + var(--space-200)) var(--space-200) auto auto;
    opacity: 0;
    pointer-events: none;
    position: absolute;
    transition: opacity var(--motion-normal) var(--motion-easing-emphasized);
  }

  .header-tools .actions {
    flex: 1 0 0;
    grid-area: share;
    justify-content: flex-end;
    justify-self: end;
    min-inline-size: max-content;
    opacity: 1;
    position: static;
  }

  .expanded .actions,
  .tile:where(:fullscreen) .actions {
    inset-block-start: calc(var(--safe-top) + var(--space-200));
    inset-inline-end: calc(var(--safe-right) + var(--space-200));
    opacity: 1;
    pointer-events: auto;
  }

  .revealed .actions,
  .audible .actions,
  .tile .actions:focus-within,
  .tile .actions:has(:global([aria-pressed='true'], [aria-expanded='true'])) {
    opacity: 1;
    pointer-events: auto;
  }

  @media (any-hover: hover) {
    .tile:hover .actions {
      opacity: 1;
      pointer-events: auto;
    }
  }

  @media (pointer: coarse) {
    .actions :global(.tile-action) {
      --button-height: var(--target-hit);
    }
  }

  .actions :global(.tile-action),
  .stop-watching :global(.tile-action) {
    --button-container: var(--tile-scrim);
    --button-container-hover: color-mix(in srgb, var(--picker-black) 80%, transparent);
    --button-container-active: var(--picker-black);

    backdrop-filter: blur(0.5rem);
    color: var(--picker-white);
  }

  .volume {
    align-items: center;
    background: var(--bg-container);
    border: var(--border-width) solid var(--bg-container-line);
    border-radius: var(--radii-300);
    box-shadow: var(--shadow-float);
    color: var(--bg-on-container);
    display: flex;
    gap: var(--space-150);
    inline-size: min(14rem, calc(100% - var(--space-400)));
    inset: calc(
        var(--tile-top-clearance, 0px) + var(--space-200) + var(--control-height-300) +
          var(--space-100)
      )
      var(--space-200) auto auto;
    padding: var(--space-150) var(--space-200);
    position: absolute;
  }

  .volume.detached {
    box-sizing: border-box;
    inline-size: 100%;
    position: static;
  }

  .overlaid .volume {
    flex: none;
    inline-size: auto;
    margin: var(--space-100) var(--space-200);
    position: static;
  }

  .tile.with-header-tools > :is(.volume, :global(.zoom-controls)) {
    box-sizing: border-box;
    inline-size: min(14rem, calc(100% - var(--space-400)));
    inset: max(var(--space-200), var(--tile-top-clearance)) var(--space-200) auto auto;
    margin: 0;
    position: absolute;
  }

  .reading {
    color: var(--bg-on-container);
    flex: none;
    font-size: var(--font-size-small);
    font-variant-numeric: tabular-nums;
    inline-size: 2.5rem;
    text-align: end;
  }

  @supports not (color: color-mix(in srgb, black, white)) {
    .tile,
    .header-tools {
      --tile-scrim: var(--call-tile-scrim);
    }

    .tile.speaking.video-on::after {
      box-shadow: inset 0 0 0 0.3125rem var(--success-main);
    }

    .actions :global(.tile-action),
    .stop-watching :global(.tile-action) {
      --button-container-hover: var(--call-tile-scrim-hover);
    }
  }
</style>
