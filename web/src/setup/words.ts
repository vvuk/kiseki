// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Setup's words for the daemon's state (pure, tested in words.test.ts).
import type { Link } from '../lib/api/client';
import type { Summary } from '../lib/api/types';
import type { ConfigKind, SetupState } from './types';

export type Tone = 'ok' | 'warn' | 'fault' | '';

export interface Pill {
  text: string;
  tone: Tone;
  title: string;
}

const SUMMARY_WORDS: Record<Summary, string> = {
  'config-error': 'Config error',
  'no-device': 'No device',
  connecting: 'Connecting to devices',
  idle: 'Idle',
  printing: 'Printing',
  paused: 'Paused',
  faulted: 'Faulted',
  shutdown: 'Shut down',
};

export const KIND_WORDS: Record<ConfigKind, { text: string; tone: Tone }> = {
  missing: { text: 'No printer defined', tone: 'warn' },
  empty: { text: 'No printer defined', tone: 'warn' },
  errors: { text: 'Config has errors', tone: 'fault' },
  ok: { text: 'Config loads', tone: 'ok' },
};

/** The header's pill: the link first, then the config state, then the
 *  daemon's summary. */
export function statePill(s: { link: Link; state: SetupState | null; error: string | null }): Pill {
  if (s.link === 'connecting') return { text: 'Connecting', tone: '', title: 'Opening the connection to the daemon' };
  if (s.link !== 'open') return { text: 'Disconnected', tone: 'fault', title: 'No connection to the daemon: reconnecting' };
  if (!s.state) return s.error ? { text: 'State unknown', tone: 'fault', title: s.error } : { text: 'Updating', tone: '', title: 'Asking the daemon' };
  const k = KIND_WORDS[s.state.config.kind];
  const sum = s.state.summary;
  const now = s.state.config.kind !== 'ok' ? k.text : (SUMMARY_WORDS[sum] ?? sum);
  if (s.state.config.changed)
    return {
      text: 'Saved, not applied',
      tone: 'warn',
      title: `The config file changed since the daemon loaded it (running: ${now.toLowerCase()}). Save and apply to use it.`,
    };
  if (s.state.config.kind !== 'ok') return { text: k.text, tone: k.tone, title: s.state.config.path };
  const tone: Tone = sum === 'faulted' || sum === 'shutdown' ? 'fault' : sum === 'idle' || sum === 'printing' ? 'ok' : 'warn';
  return { text: SUMMARY_WORDS[sum] ?? sum, tone, title: `The config loads; the printer is ${SUMMARY_WORDS[sum]?.toLowerCase() ?? sum}` };
}

/** Whether applying a config may end a running session (the confirm):
 *  not known (no state yet, or it failed) asks too. */
export function applyEndsSession(summary: Summary | undefined): boolean {
  return summary !== 'config-error';
}

/** "1 error", "2 warnings". */
export function count(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? '' : 's'}`;
}
