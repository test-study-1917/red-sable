import uFuzzy from '@leeoniya/ufuzzy';

const matcher = new uFuzzy({
  unicode: true,
  interSplit: "[^\\p{L}\\d']+",
  intraSplit: '\\p{Ll}\\p{Lu}',
  intraBound: '\\p{L}\\d|\\d\\p{L}|\\p{Ll}\\p{Lu}',
  intraChars: "[\\p{L}\\d']",
  intraContr: "'\\p{L}{1,2}\\b",
  intraIns: Infinity,
});

const CONFUSABLES = new Map<string, string>();
for (const [letters, latin] of Object.entries({
  авекмнорстухіјѕһԁԛԝӏ: 'abekmhopctyxijshdqwl',
  αβεηικμνορτχυζ: 'abehikmnoptxyz',
})) {
  for (const [index, char] of Array.from(letters).entries()) {
    CONFUSABLES.set(char, latin[index]);
    CONFUSABLES.set(char.toUpperCase(), latin[index].toUpperCase());
  }
}

function fold(text: string, origin?: number[]): string {
  let folded = '';
  let offset = 0;
  for (const char of text) {
    for (const unit of char.normalize('NFKC')) {
      folded += CONFUSABLES.get(unit) ?? unit;
    }
    if (origin) {
      while (origin.length < folded.length) origin.push(offset);
    }
    offset += char.length;
  }
  origin?.push(offset);
  return uFuzzy.latinize(folded);
}

function search(haystack: string[], query: string): { idx: number; ranges: number[] }[] {
  const result = matcher.search(haystack, fold(query));
  if (result[1] === null) return [];
  const [, info, order] = result;
  return order.map((rank) => ({ idx: info.idx[rank], ranges: info.ranges[rank] }));
}

export function fuzzyFilter<T>(
  items: readonly T[],
  query: string,
  text: (item: T) => string,
  limit: number
): T[] {
  const trimmed = query.trim();
  if (trimmed === '') return items.slice(0, limit);

  return search(
    items.map((item) => fold(text(item))),
    trimmed
  )
    .slice(0, limit)
    .map(({ idx }) => items[idx]);
}

export function fuzzyMatchParts(text: string, query: string): { text: string; match: boolean }[] {
  const origin: number[] = [];
  const hit = query.trim() === '' ? undefined : search([fold(text, origin)], query.trim()).at(0);
  if (hit === undefined) return [{ text, match: false }];

  const parts: { text: string; match: boolean }[] = [];
  let at = 0;
  for (let index = 0; index < hit.ranges.length; index += 2) {
    const start = Math.max(at, origin[hit.ranges[index]]);
    let after = hit.ranges[index + 1];
    // An expanded ligature can end partway through a match, but its glyph stays whole.
    while (origin[after] === origin[after - 1]) after += 1;
    const end = origin[after];
    if (start === end) continue;
    if (start > at) parts.push({ text: text.slice(at, start), match: false });
    parts.push({ text: text.slice(start, end), match: true });
    at = end;
  }
  if (at < text.length) parts.push({ text: text.slice(at), match: false });
  return parts;
}
