import { expect, test, vi } from 'vitest';
import { page, userEvent } from 'vitest/browser';
import { LocalAudioTrack, LocalTrackPublication, RoomEvent, Track } from 'livekit-client';
import { preferences } from '#lib/settings/preferences.svelte.js';
import { createLivekitTransport } from './livekit-transport';
import { createVoiceFilterBank } from './voice-filter';

test('changing microphone processing updates the published track without unmuting it', async () => {
  await userEvent.click(page.elementLocator(document.body));
  const context = new AudioContext();
  const input = context.createMediaStreamDestination().stream.getAudioTracks()[0];
  const track = new LocalAudioTrack(input, undefined, false, context);
  const restart = vi.spyOn(track, 'restartTrack').mockResolvedValue(undefined);
  const transport = createLivekitTransport({ encryptMedia: false });
  const room = transport.room;
  const publication = new LocalTrackPublication(
    Track.Kind.Audio,
    {
      sid: 'mic',
      name: 'microphone',
      source: Track.sourceToProto(Track.Source.Microphone),
    } as ConstructorParameters<typeof LocalTrackPublication>[1],
    track
  );
  try {
    await track.mute();
    room.emit(RoomEvent.LocalTrackPublished, publication, room.localParticipant);
    preferences.voiceIsolation = true;
    await expect.poll(() => track.getProcessor()?.name).toBe('rnnoise');
    expect(room.options.audioCaptureDefaults?.noiseSuppression).toBe(false);
    expect(track.isMuted).toBe(true);
    preferences.voiceIsolation = false;
    await expect.poll(() => restart.mock.calls.length).toBe(2);
    expect(restart).toHaveBeenLastCalledWith(expect.objectContaining({ noiseSuppression: true }));
    expect(track.getProcessor()).toBeUndefined();
    expect(track.isMuted).toBe(true);
    expect(track.mediaStreamTrack.enabled).toBe(false);
  } finally {
    await transport.disconnect();
    preferences.voiceIsolation = false;
    restart.mockRestore();
    track.stop();
    await context.close();
  }
});

test('processes audio through RNNoise and stops when the filter is destroyed', async () => {
  const bank = createVoiceFilterBank();
  const context = bank.context;
  const button = document.createElement('button');
  button.textContent = 'Start test audio';
  button.onclick = () => void context.resume();
  document.body.append(button);
  const oscillator = context.createOscillator();
  const gain = context.createGain();
  const analyser = context.createAnalyser();
  const filter = await bank.create();
  const samples = new Float32Array(analyser.fftSize);
  const level = () => {
    analyser.getFloatTimeDomainData(samples);
    return Math.sqrt(samples.reduce((sum, sample) => sum + sample * sample, 0) / samples.length);
  };

  try {
    await userEvent.click(page.getByRole('button', { name: 'Start test audio' }));
    oscillator.frequency.value = 200;
    gain.gain.value = 0.1;
    oscillator.connect(gain).connect(filter).connect(analyser).connect(context.destination);
    oscillator.start();

    await expect.poll(level).toBeGreaterThan(0.001);
    filter.destroy();
    await expect.poll(level).toBe(0);
  } finally {
    oscillator.stop();
    oscillator.disconnect();
    filter.destroy();
    filter.disconnect();
    gain.disconnect();
    analyser.disconnect();
    bank.close();
    button.remove();
  }
});
