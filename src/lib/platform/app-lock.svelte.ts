import { on } from 'svelte/events';

import type { AppLockGrace } from '#lib/settings/definitions.js';
import { preferences, setPreference } from '#lib/settings/preferences.svelte.js';

import { authenticateOwner, setAppLockCover, type OwnerAuthentication } from './app-lock.js';
import { isNativeMobile } from './os.js';

const GRACE_MS: Record<AppLockGrace, number> = {
  immediate: 0,
  '1m': 60_000,
  '5m': 5 * 60_000,
  '15m': 15 * 60_000,
};

export interface AppLockDeps {
  enabled: () => boolean;
  grace: () => AppLockGrace;
  now: () => number;
  authenticate: () => Promise<OwnerAuthentication>;
  setEnabled: (enabled: boolean) => void;
}

export class AppLock {
  locked = $state(false);
  needsCredential = $state(false);
  enabling = $state(false);
  #hidden = $state(false);
  #hiddenAt: number | null = null;
  #prompting = false;
  readonly #deps: AppLockDeps;

  constructor(deps: AppLockDeps) {
    this.#deps = deps;
    this.locked = deps.enabled();
  }

  get covered(): boolean {
    return this.locked || this.#hidden;
  }

  hide(): void {
    if (!this.#deps.enabled() || this.locked || this.#prompting) return;
    this.#hidden = true;
    this.#hiddenAt ??= this.#deps.now();
    if (GRACE_MS[this.#deps.grace()] === 0) this.locked = true;
  }

  show(): void {
    this.#hidden = false;
    const hiddenAt = this.#hiddenAt;
    this.#hiddenAt = null;
    if (!this.#deps.enabled() || hiddenAt === null) return;
    const away = this.#deps.now() - hiddenAt;
    if (away < 0 || away >= GRACE_MS[this.#deps.grace()]) this.locked = true;
  }

  async unlock(): Promise<void> {
    if (!this.locked) return;
    if ((await this.#ask()) !== 'granted') return;
    this.locked = false;
    this.#hiddenAt = null;
  }

  async setEnabled(enabled: boolean): Promise<void> {
    if (this.enabling) return;
    if (!enabled) {
      this.#deps.setEnabled(false);
      return;
    }
    this.enabling = true;
    try {
      if ((await this.#ask()) === 'granted') this.#deps.setEnabled(true);
    } finally {
      this.enabling = false;
    }
  }

  track(): void {
    $effect(() => {
      const enabled = this.#deps.enabled();
      setAppLockCover(enabled);
      if (!enabled) this.locked = false;
    });
    $effect(() => {
      return on(document, 'visibilitychange', () => {
        if (document.visibilityState === 'hidden') {
          this.hide();
          return;
        }
        this.show();
      });
    });
  }

  async #ask(): Promise<OwnerAuthentication> {
    if (this.#prompting) return 'denied';
    this.#prompting = true;
    try {
      const result = await this.#deps.authenticate();
      this.needsCredential = result === 'unprotected';
      return result;
    } finally {
      this.#prompting = false;
    }
  }
}

export const appLock = new AppLock({
  enabled: () => isNativeMobile() && preferences.appLock,
  grace: () => preferences.appLockGrace,
  now: Date.now,
  authenticate: authenticateOwner,
  setEnabled: (enabled) => {
    setPreference('appLock', enabled);
  },
});
