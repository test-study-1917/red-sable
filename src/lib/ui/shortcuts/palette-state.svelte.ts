import { supportsTouch } from '#lib/platform/os.js';

class PaletteState {
  open = $state(false);
  #proxy: HTMLInputElement | null = null;

  // Mobile webviews require focus during the tap, before the room field mounts.
  raiseKeyboard(): void {
    if (!supportsTouch()) return;
    const proxy = document.createElement('input');
    proxy.tabIndex = -1;
    proxy.setAttribute('aria-hidden', 'true');
    proxy.style.cssText =
      'position:fixed;inset:0;width:1px;height:1px;opacity:0;pointer-events:none;font-size:16px';
    proxy.addEventListener(
      'blur',
      () => {
        proxy.remove();
        this.#proxy = null;
      },
      { once: true }
    );
    document.body.append(proxy);
    proxy.focus({ preventScroll: true });
    this.#proxy = proxy;
  }

  transferKeyboard(input: HTMLInputElement): string {
    if (!this.#proxy) return '';
    const typed = this.#proxy.value;
    input.focus({ preventScroll: true });
    return typed;
  }
}

class ShortcutsHelpState {
  open = $state(false);
}

export const paletteState = new PaletteState();
export const shortcutsHelpState = new ShortcutsHelpState();
