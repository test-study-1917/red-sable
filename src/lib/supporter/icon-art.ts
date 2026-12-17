import logo from '#lib/assets/res/svg/logo.svg?raw';
import ukraine from '#lib/supporter/app-icons/ukraine.svg?raw';
import palestine from '#lib/supporter/app-icons/palestine.svg?raw';

function flagIconPaths(svg: string) {
  const flag = /<g id="flag"[^>]*>([\s\S]*?)<\/g>/.exec(svg)?.[1];
  if (!flag) throw new Error('Missing flag group in app icon');
  return [...flag.matchAll(/<path fill="([^"]+)" d="([^"]+)"\s*\/>/g)].map(([, fill, d]) => ({
    fill,
    d,
  }));
}

export const FLAG_ICON_PATHS: Partial<Record<string, Array<{ fill: string; d: string }>>> = {
  ukraine: flagIconPaths(ukraine),
  palestine: flagIconPaths(palestine),
};

export const SABLE_PATHS = [...logo.matchAll(/\bd="([^"]+)"/g)].map((match) => match[1]);
