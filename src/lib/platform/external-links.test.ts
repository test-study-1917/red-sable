// @vitest-environment happy-dom

import { render, screen } from '@testing-library/svelte';
import { userEvent } from '@testing-library/user-event';
import { afterEach, expect, test, vi } from 'vitest';

const mocks = vi.hoisted(() => ({ invoke: vi.fn().mockResolvedValue(undefined) }));

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true, invoke: mocks.invoke }));

import ExternalLinkConfirm from '#lib/ui/ExternalLinkConfirm.svelte';
import { preferences } from '#lib/settings/preferences.svelte.js';
import { externalLinkRequest } from './external-link-request.svelte';
import { followExternalLink } from './external-links';

afterEach(() => {
  externalLinkRequest.current = null;
  preferences.confirmExternalLinks = false;
  preferences.trustedLinkDomains = '';
  mocks.invoke.mockClear();
  vi.restoreAllMocks();
});

function click(href: string, target = '_blank', text = ''): MouseEvent {
  const anchor = document.createElement('a');
  anchor.href = href;
  anchor.textContent = text;
  anchor.target = target;
  const event = new MouseEvent('click', { button: 0, cancelable: true });
  followExternalLink(event, anchor);
  return event;
}

test.each(['https://example.org/', 'mailto:alice@example.org', 'tel:+15550100'])(
  'opens %s through the native opener',
  (href) => {
    const event = click(href);

    expect(event.defaultPrevented).toBe(true);
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith('open_external_url', { url: href });
  }
);

test('leaves an in-app link to the webview', () => {
  const event = click('https://example.org/', '');

  expect(event.defaultPrevented).toBe(false);
  expect(mocks.invoke).not.toHaveBeenCalled();
});

test('asks before handing an app link to the OS', () => {
  const event = click('discord://-/channels/1/2');

  expect(event.defaultPrevented).toBe(true);
  expect(mocks.invoke).not.toHaveBeenCalled();
  expect(externalLinkRequest.current).toBe('discord://-/channels/1/2');
});

test.each(['file:///etc/passwd', 'javascript:alert(1)', 'ms-msdt:/id'])(
  'swallows a click on %s',
  (href) => {
    const event = click(href);

    expect(event.defaultPrevented).toBe(true);
    expect(externalLinkRequest.current).toBeNull();
  }
);

test('asks before opening an untrusted web link once confirming is on', () => {
  preferences.confirmExternalLinks = true;
  const event = click('https://example.org/');

  expect(event.defaultPrevented).toBe(true);
  expect(mocks.invoke).not.toHaveBeenCalled();
  expect(externalLinkRequest.current).toBe('https://example.org/');
});

test('opens a trusted web link without asking', () => {
  preferences.confirmExternalLinks = true;
  preferences.trustedLinkDomains = '*.example.org';
  click('https://a.example.org/');

  expect(externalLinkRequest.current).toBeNull();
  expect(mocks.invoke).toHaveBeenCalledOnce();
});

test('asks about a trusted link whose text names another site', () => {
  preferences.confirmExternalLinks = true;
  preferences.trustedLinkDomains = 'example.org';
  click('https://example.org/', '_blank', 'https://paypal.com');

  expect(externalLinkRequest.current).toBe('https://example.org/');
  expect(externalLinkRequest.claimedHost).toBe('paypal.com');
  expect(mocks.invoke).not.toHaveBeenCalled();
});

test('a disguised link always shows both hosts and cannot add trust, even with prompting off', async () => {
  const user = userEvent.setup();
  render(ExternalLinkConfirm);
  click('https://actual.example/path', '_blank', 'https://bank.example');
  const warning = await screen.findByRole('alert');
  expect(warning).toHaveTextContent('bank.example');
  expect(warning).toHaveTextContent('actual.example');
  expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
  await user.click(screen.getByRole('button', { name: 'Cancel' }));
  expect(mocks.invoke).not.toHaveBeenCalled();
  expect(preferences.trustedLinkDomains).toBe('');
});

test('trust is saved only on confirmation and the original URL opens once', async () => {
  preferences.confirmExternalLinks = true;
  const user = userEvent.setup();
  render(ExternalLinkConfirm);
  const url = 'https://actual.example:8443/path?q=1#page';
  click(url);
  await user.click(await screen.findByRole('checkbox', { name: 'Always trust actual.example' }));
  expect(preferences.trustedLinkDomains).toBe('');
  await user.click(screen.getByRole('button', { name: 'Open link' }));
  expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith('open_external_url', { url });
  expect(preferences.trustedLinkDomains).toBe('actual.example');
});

test('only the opener receives URL credentials, even if the opener echoes them on failure', async () => {
  const user = userEvent.setup();
  const url = 'https://private-user:private-pass@actual.example:8443/path?q=1#page';
  const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
  mocks.invoke.mockRejectedValueOnce(new Error(url));
  render(ExternalLinkConfirm);
  click(url);

  expect(await screen.findByRole('alert')).toHaveTextContent('actual.example');
  expect(screen.getByText('https://actual.example:8443/path?q=1#page')).toBeVisible();
  expect(screen.getByRole('dialog').textContent).not.toMatch(/private-user|private-pass/);
  expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
  await user.click(screen.getByRole('button', { name: 'Open link' }));
  expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith('open_external_url', { url });
  expect(warn).toHaveBeenCalledWith('[sable links] app link unavailable');
  expect(warn.mock.calls.flat().map(String).join('\n')).not.toMatch(/private-user|private-pass/);
});

test('credentials cannot disguise the actual host even if it is trusted', () => {
  preferences.trustedLinkDomains = 'actual.example';
  const href = 'https://bank.example@actual.example/';
  click(href);
  expect(externalLinkRequest.current).toBe(href);
  expect(mocks.invoke).not.toHaveBeenCalled();
});

test.each(['mailto:alice@example.org', 'tel:+15550100'])(
  'domain prompts leave %s to the native opener',
  (url) => {
    preferences.confirmExternalLinks = true;
    click(url);
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith('open_external_url', { url });
  }
);

test.each(['matrix:u/alice:example.org', location.origin + '/rooms'])(
  'leaves internal links alone: %s',
  (url) => {
    preferences.confirmExternalLinks = true;
    expect(click(url).defaultPrevented).toBe(false);
    expect(externalLinkRequest.current).toBeNull();
    expect(mocks.invoke).not.toHaveBeenCalled();
  }
);
