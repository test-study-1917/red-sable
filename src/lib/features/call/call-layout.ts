import type { CallMemberView } from '#src/generated/protocol';
import type { CallParticipant, CallTransportState } from './call-transport';

export type CallTileSource = 'camera' | 'screen';

export type CallTile = {
  key: string;
  participant: CallParticipant;
  source: CallTileSource;
  watching: boolean;
};

const visible = (participant: CallParticipant, track: CallParticipant['camera']): boolean =>
  track !== undefined && !track.muted && (participant.local === true || track.subscribed);

export function screenShareVisible(participant: CallParticipant): boolean {
  return visible(participant, participant.screenShare);
}

export function cameraVisible(participant: CallParticipant): boolean {
  return visible(participant, participant.camera);
}

const publishesAnything = (participant: CallParticipant): boolean =>
  Boolean(participant.microphone ?? participant.camera ?? participant.screenShare);

export function presentParticipants(
  { self, participants }: Pick<CallTransportState, 'self' | 'participants'>,
  members: readonly Pick<CallMemberView, 'identity'>[]
): CallParticipant[] {
  const present = new Map<string, CallParticipant>();
  if (self) present.set(self.identity, self);
  for (const { identity } of members) {
    if (identity === self?.identity) continue;
    present.set(identity, { identity, connectionQuality: 'lost' });
  }
  for (const participant of participants) {
    if (participant.identity === self?.identity) continue;
    if (present.has(participant.identity) || publishesAnything(participant)) {
      present.set(participant.identity, participant);
    }
  }
  return [...present.values()];
}

export function callTiles(
  participants: readonly CallParticipant[],
  watchedScreenShareIds: readonly string[] = []
): CallTile[] {
  const tiles: CallTile[] = [];
  for (const participant of participants) {
    tiles.push({
      key: `${participant.identity}:camera`,
      participant,
      source: 'camera',
      watching: false,
    });
    const screenShare = participant.screenShare;
    if (screenShare && !screenShare.muted) {
      tiles.push({
        key: `${participant.backendId ?? 'legacy'}:${participant.identity}:screen`,
        participant,
        source: 'screen',
        watching: participant.local === true || watchedScreenShareIds.includes(screenShare.id),
      });
    }
  }
  return tiles;
}

export function featuredTiles(tiles: readonly CallTile[], pinned: string | null): CallTile[] {
  if (pinned !== null) {
    const tile = tiles.find((candidate) => candidate.key === pinned);
    if (tile && (tile.source === 'camera' || tile.watching)) return [tile];
  }
  const screens = tiles.filter((tile) => tile.source === 'screen' && tile.watching);
  const remote = screens.filter((tile) => !tile.participant.local);
  return remote.length > 0 ? remote : screens;
}

export type CallPin = { pinned: string | null; gridForced: boolean };

const only = (tiles: readonly CallTile[], tile: CallTile): boolean =>
  tiles.length === 1 && tiles[0].key === tile.key;

export function togglePin(
  tiles: readonly CallTile[],
  featured: readonly CallTile[],
  tile: CallTile
): CallPin {
  if (!only(featured, tile)) return { pinned: tile.key, gridForced: false };
  return { pinned: null, gridForced: only(featuredTiles(tiles, null), tile) };
}

export const GRID_GAP_PX = 8;
const NARROW_STAGE_PX = 560;

function* gridCandidates(count: number) {
  let previousRows = 0;
  for (let columns = 1; columns <= count; columns += 1) {
    const rows = Math.ceil(count / columns);
    if (rows === previousRows) continue;
    previousRows = rows;
    yield { columns, rows };
  }
}

function fluidTileWidth(count: number, blockSize: string, aspect: string): string {
  const candidates = ['0px'];
  for (const { columns, rows } of gridCandidates(count)) {
    // Leave a few layout subpixels of slack per tile so rounding cannot wrap a full row.
    const width = `(100% - ${GRID_GAP_PX * (columns - 1)}px) / ${columns} - 0.0625px`;
    const height = `(${blockSize} - ${GRID_GAP_PX * (rows - 1)}px) / ${rows}`;
    candidates.push(`min(${width}, ${height} * ${aspect})`);
  }
  return `max(${candidates.join(', ')})`;
}

const measuredGrids = new WeakMap<Element, () => void>();

export function refreshMeasuredCallGrid(slot: HTMLElement): void {
  const grid = slot.closest('[data-measured-call-grid]');
  if (grid) measuredGrids.get(grid)?.();
}

export function sizeCallGrid(
  node: HTMLElement,
  count: number,
  squareWhenNarrow = false
): (() => void) | undefined {
  const usesContainerUnits = CSS.supports('block-size', '1cqb');
  const blockSize = usesContainerUnits ? '100cqb' : 'var(--measured-grid-height, 0px)';
  node.style.setProperty('--wide-tile-width', fluidTileWidth(count, blockSize, '(16 / 9)'));
  if (squareWhenNarrow)
    node.style.setProperty('--square-tile-width', fluidTileWidth(count, blockSize, '1'));
  if (usesContainerUnits) return;

  // Older WebViews still use the same CSS fit and real-time percentage width.
  // Measure only the height budget and (for the regular grid) the aspect breakpoint.
  let height = -1;
  let square: boolean | undefined;
  const measure = () => {
    const nextHeight = node.clientHeight;
    const nextSquare = squareWhenNarrow && node.clientWidth < NARROW_STAGE_PX;
    if (nextHeight !== height) {
      height = nextHeight;
      node.style.setProperty('--measured-grid-height', `${height}px`);
    }
    if (!squareWhenNarrow || nextSquare === square) return;
    square = nextSquare;
    node.style.setProperty('--measured-tile-aspect', square ? '1' : '16 / 9');
    node.style.setProperty(
      '--measured-tile-width',
      square ? 'var(--square-tile-width)' : 'var(--wide-tile-width)'
    );
  };
  measuredGrids.set(node, measure);
  node.dataset.measuredCallGrid = '';
  measure();
  const observer = new ResizeObserver(measure);
  observer.observe(node);
  return () => {
    observer.disconnect();
    measuredGrids.delete(node);
    delete node.dataset.measuredCallGrid;
  };
}
