import { expect, test } from 'vitest';
import { userEvent } from 'vitest/browser';
import { render } from 'vitest-browser-svelte';

import AudioPlayer from './AudioPlayer.svelte';

test('the speed button changes playback rate and leaves room to seek in a narrow message', async () => {
  const screen = await render(AudioPlayer, {
    src: 'blob:song',
    label: 'song.mp3',
    filename: 'song.mp3',
  });
  screen.container.style.width = '228px';
  await userEvent.click(screen.getByRole('button', { name: /Playback speed/ }));

  expect(screen.container.querySelector('audio')?.playbackRate).toBe(1.25);
  expect(screen.getByRole('slider', { name: 'Seek' }).element().clientWidth).toBeGreaterThanOrEqual(
    40
  );
});
