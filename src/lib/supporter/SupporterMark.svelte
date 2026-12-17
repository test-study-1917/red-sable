<script lang="ts">
  import { FLAG_ICON_PATHS, SABLE_PATHS } from './icon-art.js';
  import {
    isSupporterColors,
    supporterButtonText,
    supporterColor,
    supporterGradientAngle,
    supporterVariant,
    supportsSupporterColors,
    DEFAULT_SUPPORTER_BACKGROUND_COLOR,
    type SupporterAppearance,
  } from './variants.js';

  let {
    variant = 'gold',
    shape = 'circle',
    customBackground = false,
    backgroundColor = DEFAULT_SUPPORTER_BACKGROUND_COLOR,
    color,
    colors,
    gradientAngle,
  }: Partial<SupporterAppearance> = $props();
  const id = $props.id();
  let chosen = $derived(supporterVariant(variant));
  let flagPaths = $derived(FLAG_ICON_PATHS[chosen]);
  let customizable = $derived(supportsSupporterColors(chosen));
  let customStops = $derived.by(() => {
    if (!customizable || !isSupporterColors(colors)) return null;
    const count = colors.length;
    return colors.map((col, index) => ({
      color: supporterColor(col),
      offset: String(index / (count - 1)),
    }));
  });
  let customCoords = $derived.by(() => {
    const angle = supporterGradientAngle(gradientAngle);
    const rad = ((angle - 90) * Math.PI) / 180;
    const dx = Math.cos(rad);
    const dy = Math.sin(rad);
    const x1 = Math.round((0.5 - 0.5 * dx) * 1000) / 10;
    const y1 = Math.round((0.5 - 0.5 * dy) * 1000) / 10;
    const x2 = Math.round((0.5 + 0.5 * dx) * 1000) / 10;
    const y2 = Math.round((0.5 + 0.5 * dy) * 1000) / 10;
    return { x1: `${x1}%`, y1: `${y1}%`, x2: `${x2}%`, y2: `${y2}%` };
  });
  let backing = $derived(
    customBackground
      ? supporterColor(backgroundColor, DEFAULT_SUPPORTER_BACKGROUND_COLOR)
      : customizable &&
          supporterButtonText(customStops ? colors?.[0] : color) === 'var(--supporter-white)'
        ? 'var(--supporter-white)'
        : 'var(--supporter-card-bg)'
  );
</script>

<svg
  class="supporter-mark"
  data-variant={chosen}
  style:color={customizable && !customStops ? supporterColor(color) : undefined}
  viewBox="0 0 512 512"
  fill="none"
  aria-hidden="true"
  xmlns="http://www.w3.org/2000/svg"
>
  <defs>
    {#if flagPaths}
      <pattern {id} width="512" height="512" patternUnits="userSpaceOnUse">
        {#each flagPaths as path, index (index)}
          <path fill={path.fill} d={path.d} />
        {/each}
      </pattern>
    {:else if customStops}
      <linearGradient {id} {...customCoords}>
        {#each customStops as stop, index (index)}
          <stop offset={stop.offset} stop-color={stop.color} />
        {/each}
      </linearGradient>
    {/if}
  </defs>
  {#if shape === 'circle'}
    <circle fill={backing} cx="256" cy="256" r="256" />
  {:else if shape === 'heart'}
    <path
      fill={backing}
      d="M256 492 58 302C-64 184 43 5 166 56c38 16 65 44 90 77 25-33 52-61 90-77 123-51 230 128 108 246Z"
    />
  {:else if shape === 'square'}
    <rect fill={backing} width="512" height="512" rx="112" />
  {/if}
  <g
    transform={shape === 'heart'
      ? 'translate(82 55) scale(.68)'
      : shape === 'square'
        ? 'translate(26 26) scale(.9)'
        : undefined}
  >
    <path fill={flagPaths || customStops ? `url(#${id})` : 'currentColor'} d={SABLE_PATHS[0]} />
    <path
      fill={flagPaths ? 'var(--supporter-black)' : backing}
      opacity={flagPaths ? '0.2' : '0.45'}
      d={SABLE_PATHS[1]}
    />
  </g>
</svg>

<style>
  .supporter-mark {
    color: var(--supporter-gold);
    display: block;
    flex-shrink: 0;
    height: 100%;
    width: 100%;
  }
</style>
