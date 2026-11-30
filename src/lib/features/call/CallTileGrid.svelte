<script lang="ts">
  import type { Snippet } from 'svelte';
  import { GRID_GAP_PX, sizeCallGrid } from './call-layout';

  interface Props {
    alone: boolean;
    count: number;
    children: Snippet;
  }

  let { alone, count, children }: Props = $props();
</script>

<ul
  class={['grid', { alone }]}
  {@attach (node) => sizeCallGrid(node, count, true)}
  style:--grid-gap="{GRID_GAP_PX}px"
>
  {@render children()}
</ul>

<style>
  .grid {
    container: call-tiles / size;
    display: flex;
    flex: 1;
    flex-wrap: wrap;
    gap: var(--grid-gap);
    list-style: none;
    margin: 0;
    min-height: 0;
    min-width: 0;
    padding: 0;
    place-content: center;
  }

  .grid > :global(.tile) {
    --tile-width-at-aspect: var(--wide-tile-width, 0px);
    --tile-width: var(--measured-tile-width, var(--tile-width-at-aspect));

    aspect-ratio: var(--measured-tile-aspect, var(--tile-aspect, 16 / 9));
    inline-size: var(--tile-width);
  }

  @container call-tiles (width < 560px) {
    .grid > :global(.tile) {
      --tile-aspect: 1;
      --tile-width-at-aspect: var(--square-tile-width, 0px);
    }
  }

  .grid.alone {
    align-content: center;
    flex-flow: column nowrap;
    gap: var(--space-400);
  }

  .grid.alone > :global(.tile) {
    align-self: center;
    inline-size: min(var(--tile-width), 26rem);
  }
</style>
