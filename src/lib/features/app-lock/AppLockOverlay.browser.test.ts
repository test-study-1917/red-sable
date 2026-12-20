import { authenticate } from '@tauri-apps/plugin-biometric';
import { tick } from 'svelte';
import { afterEach, expect, test, vi } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';

import { setLanguage } from '#lib/i18n.js';
import { appLock } from '#lib/platform/app-lock.svelte.js';
import AppLockOverlay from './AppLockOverlay.svelte';

vi.mock('@tauri-apps/plugin-biometric', () => ({ authenticate: vi.fn() }));

afterEach(() => {
  appLock.locked = false;
  appLock.needsCredential = false;
  vi.mocked(authenticate).mockReset();
  vi.restoreAllMocks();
});

test.each(['userCancel', 'passcodeNotSet'])(
  'a translation update after %s does not prompt again until an explicit retry',
  async (code) => {
    await setLanguage('en');
    appLock.locked = true;
    vi.mocked(authenticate).mockRejectedValue({ code });
    const screen = await render(AppLockOverlay);
    await expect.element(screen.getByRole('dialog')).toBeVisible();
    expect(authenticate).toHaveBeenCalledOnce();

    await setLanguage('zh-Hans');
    const unlock = screen.getByRole('button', { name: '解锁' });
    await expect.element(unlock).toBeVisible();
    expect(authenticate).toHaveBeenCalledOnce();
    expect(appLock.covered).toBe(true);
    expect(appLock.needsCredential).toBe(code === 'passcodeNotSet');

    vi.mocked(authenticate).mockResolvedValueOnce();
    await userEvent.click(unlock);
    expect(authenticate).toHaveBeenCalledTimes(2);
    await expect.element(screen.getByRole('dialog')).not.toBeInTheDocument();
    expect(appLock.covered).toBe(false);
  }
);

test('a hidden lock prompts once when it becomes visible and once on a later return', async () => {
  const visibility = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
  appLock.locked = true;
  vi.mocked(authenticate).mockRejectedValue({ code: 'userCancel' });
  await render(AppLockOverlay);
  expect(authenticate).not.toHaveBeenCalled();

  for (const state of ['visible', 'visible', 'hidden', 'visible'] as const) {
    visibility.mockReturnValue(state);
    document.dispatchEvent(new Event('visibilitychange'));
    await tick();
  }
  expect(authenticate).toHaveBeenCalledTimes(2);
  expect(appLock.covered).toBe(true);
});
