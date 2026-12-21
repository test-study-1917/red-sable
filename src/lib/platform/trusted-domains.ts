const FILE_EXTENSIONS = new Set([
  'c',
  'cpp',
  'css',
  'csv',
  'gif',
  'go',
  'h',
  'html',
  'java',
  'jpeg',
  'jpg',
  'js',
  'json',
  'kt',
  'md',
  'pdf',
  'php',
  'png',
  'py',
  'rb',
  'rs',
  'svg',
  'swift',
  'toml',
  'ts',
  'txt',
  'xml',
  'yaml',
  'yml',
]);

function comparable(hostname: string): string {
  return hostname.trim().toLowerCase().replace(/\.$/, '');
}

export function normalizeTrustedDomain(input: string): string | null {
  const value = input.trim().toLowerCase();
  const wildcard = value.startsWith('*.');
  const bare = wildcard ? value.slice(2) : value;
  if (!/^[\p{L}\p{M}\p{N}.-]+$/u.test(bare)) return null;
  const url = URL.parse('https://' + bare);
  if (!url) return null;
  const hostname = comparable(url.hostname);
  if (
    !hostname ||
    hostname.split('.').some((label) => !label || label.startsWith('-') || label.endsWith('-'))
  )
    return null;
  if (wildcard && !hostname.includes('.')) return null;
  return wildcard ? '*.' + hostname : hostname;
}

export function parseTrustedDomains(stored: string): string[] {
  const domains = new Set<string>();
  for (const line of stored.split('\n')) {
    const pattern = normalizeTrustedDomain(line);
    if (pattern) domains.add(pattern);
  }
  return [...domains];
}

export function serializeTrustedDomains(domains: readonly string[]): string {
  return domains.join('\n');
}

/** `*.example.com` also covers the bare `example.com`. */
export function domainMatches(pattern: string, hostname: string): boolean {
  const host = comparable(hostname);
  if (!pattern.startsWith('*.')) return host === pattern;
  const base = pattern.slice(2);
  return host === base || host.endsWith(`.${base}`);
}

export function isTrustedHost(stored: string, hostname: string): boolean {
  return parseTrustedDomains(stored).some((pattern) => domainMatches(pattern, hostname));
}

export function misleadingLinkText(text: string, hostname: string): string | null {
  const actual = comparable(hostname);
  const label = text.normalize('NFKC').replace(/\p{Cf}/gu, '');
  for (const word of label.split(/\s+/)) {
    // A caption can touch the URL directly. Stop before a scheme, port or path.
    const value = word
      .replace(/^[^:/?#]+:(?![/\d])/, '')
      .replace(/^[^:/?#]*?[\p{Ps}\p{Pi}<"']+/u, '')
      .replace(/[\p{Pe}\p{Pf}>"',.。]+$/u, '');
    const scheme = /^https?:\/\//i.exec(value);
    const authority = value.slice(scheme?.[0].length ?? 0).split(/[/?#]/)[0];
    const host = authority.replace(/:\d+$/, '').toLowerCase();
    if (!scheme && !host.includes('.')) continue;
    if (
      !scheme &&
      !host.startsWith('www.') &&
      host === value.toLowerCase() &&
      FILE_EXTENSIONS.has(host.split('.').at(-1) ?? '')
    )
      continue;
    const claimed = normalizeTrustedDomain(host);
    if (claimed && claimed !== actual) return claimed;
  }
  return null;
}
