import { invoke } from '@tauri-apps/api/core';
import { authenticate } from '@tauri-apps/plugin-biometric';

import { i18n } from '../i18n.js';
import { isNativeMobile } from './os.js';

/** `unprotected` means the device has no passcode, so there is nothing to unlock with. */
export type OwnerAuthentication = 'granted' | 'denied' | 'unprotected';

export async function authenticateOwner(): Promise<OwnerAuthentication> {
  try {
    await authenticate(i18n.t('appLock.prompt'), {
      allowDeviceCredential: true,
      title: i18n.t('appLock.promptTitle'),
    });
    return 'granted';
  } catch (error) {
    if (typeof error === 'object' && error !== null && 'code' in error) {
      if (error.code === 'passcodeNotSet') return 'unprotected';
    }
    console.debug('[sable app lock] authentication not granted', error);
    return 'denied';
  }
}

export function setAppLockCover(enabled: boolean): void {
  if (!isNativeMobile()) return;
  void invoke('set_app_lock_cover', { enabled }).catch((error: unknown) => {
    console.warn('[sable app lock] the app switcher cover was not updated', error);
  });
}
