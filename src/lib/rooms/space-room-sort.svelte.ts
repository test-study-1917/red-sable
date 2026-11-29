import { SvelteSet } from 'svelte/reactivity';

import { readJson, writeJson } from '#lib/platform/local-json.js';

const STORAGE_KEY = 'sable-spaces-sorted-by-latest-message';
const sortedSpaces = new SvelteSet(
  readJson(
    STORAGE_KEY,
    (value) =>
      Array.isArray(value)
        ? value.filter((entry): entry is string => typeof entry === 'string')
        : [],
    []
  )
);

export function sortsSpaceByLatestMessage(spaceId: string): boolean {
  return sortedSpaces.has(spaceId);
}

export function setSortSpaceByLatestMessage(spaceId: string, sorted: boolean): void {
  if (sorted) sortedSpaces.add(spaceId);
  if (!sorted) sortedSpaces.delete(spaceId);
  writeJson(STORAGE_KEY, [...sortedSpaces], '[sable nav] space sort order not stored');
}
