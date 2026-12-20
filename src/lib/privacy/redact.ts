import { isUserId } from '#lib/guards.js';
import { streamerMode } from './streamer-mode.svelte.js';

const MASK = '••••••••';
const MATRIX_SIGILS = '@#!$+';

export function redact(value: string): string {
  if (value === '' || !streamerMode.hidesPersonalInfo) return value;
  return MATRIX_SIGILS.includes(value.charAt(0)) ? `${value.charAt(0)}${MASK}` : MASK;
}

/** Some room and user labels already contain the fallback ID supplied by the server. */
export function redactName(name: string | null | undefined, fallbackId: string): string {
  if (name == null || name === fallbackId) return redact(fallbackId);
  return isUserId(name) || /^[#!][^:\s]+:\S+$/.test(name) ? redact(name) : name;
}
