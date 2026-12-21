import { expect, test } from 'vitest';

import {
  domainMatches,
  isTrustedHost,
  misleadingLinkText,
  normalizeTrustedDomain,
  parseTrustedDomains,
} from './trusted-domains';

test('a wildcard covers every depth of subdomain', () => {
  expect(domainMatches('*.example.com', 'a.example.com')).toBe(true);
  expect(domainMatches('*.example.com', 'a.b.example.com')).toBe(true);
});

test('a wildcard covers the bare domain but not a lookalike', () => {
  expect(domainMatches('*.example.com', 'example.com')).toBe(true);
  expect(domainMatches('*.example.com', 'evilexample.com')).toBe(false);
  expect(domainMatches('*.example.com', 'example.com.evil.org')).toBe(false);
});

test('an exact pattern leaves subdomains alone', () => {
  expect(domainMatches('example.com', 'example.com')).toBe(true);
  expect(domainMatches('example.com', 'a.example.com')).toBe(false);
});

test('patterns compare in punycode, case-insensitively', () => {
  expect(normalizeTrustedDomain('Bücher.example')).toBe('xn--bcher-kva.example');
  expect(isTrustedHost('*.Bücher.example', new URL('https://a.bücher.example/').hostname)).toBe(
    true
  );
});

test.each([
  '',
  ' ',
  'https://example.com',
  'exa mple.com',
  'example.com/path',
  '*',
  'a@b.com',
  'a\\b.com',
  '*.com',
  '*.*.com',
  '.',
  'a..org',
  'a%2eorg',
])('rejects %j as a pattern', (input) => {
  expect(normalizeTrustedDomain(input)).toBeNull();
});

test('trusting a domain twice keeps one entry', () => {
  expect(parseTrustedDomains('Example.com\nexample.com')).toEqual(['example.com']);
});

test.each([
  ['https://paypal.com/login', 'https://evil.example/', 'paypal.com'],
  ['see https://example.com now', 'https://other.example/', 'example.com'],
  ['访问：https://example.com/帮助', 'https://other.example/', 'example.com'],
  ['「example.com」', 'https://other.example/', 'example.com'],
  ['请打开【example.com】', 'https://other.example/', 'example.com'],
  ['“example.com”。', 'https://other.example/', 'example.com'],
  ['"example.com"', 'https://other.example/', 'example.com'],
  ['example.com', 'https://www.example.com/', 'example.com'],
  ['https://pay\u200bpal.com', 'https://other.example/', 'paypal.com'],
  ['xn--bcher-kva.example', 'https://other.example/', 'xn--bcher-kva.example'],
  ['www.paypal.com', 'https://evil.example/', 'www.paypal.com'],
  ['paypal.com', 'https://evil.example/', 'paypal.com'],
  ['example.org/docs', 'https://evil.example/', 'example.org'],
])('flags %s pointing at %s', (text, href, claimed) => {
  expect(misleadingLinkText(text, new URL(href).hostname)).toBe(claimed);
});

test.each([
  ['https://example.com/a', 'https://example.com/b'],
  ['访问：https://example.com:443/帮助', 'https://example.com/'],
  ['https://example.com/doc(another.example)', 'https://example.com/'],
  ['README.md', 'https://github.com/x/y'],
  ['click here', 'https://example.com/'],
])('accepts %s pointing at %s', (text, href) => {
  expect(misleadingLinkText(text, new URL(href).hostname)).toBeNull();
});
