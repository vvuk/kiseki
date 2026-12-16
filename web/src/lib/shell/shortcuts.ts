// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The page's keyboard shortcuts (stage 4): moving between tabs and
// opening things in this page, nothing else. No shortcut sends anything
// to the printer: there is no shortcut to stop, pause, cancel, home or
// heat, because a stray key must never move or stop a machine. `/` only
// moves the focus into the console's line; text typed there and sent
// with Enter is a console command like any other, and Esc leaves the
// line (the console drops a recalled line first). This module does not
// import the app, the socket or the API; what a key does is the
// `ShortcutActions` the shell hands in, none of which reaches `App.run`
// (shortcuts.test.ts checks both; Shell.test.ts and estop-check.mjs type
// every key after every shortcut and count the requests).
//
// When a key acts: the same rule as the monitor's keys (`keyIsFree`, `lib/keys.ts`):
// no Ctrl, Alt or Cmd, not typing in a field, not on a button for space
// or Enter, and no menu, dialog or question open anywhere in the page.
// Escape is not a shortcut here: the open box closes on it itself.
//
// The monitor's own keys (1 to 4, space, p, -, Escape) stay theirs: a
// digit is a tab only right after `g` (then the monitor does not see
// it), so the two never act on the same press.
import { keyIsFree } from '../keys';

/** The window event that opens the settings (the top bar holds them). */
export const SETTINGS_EVENT = 'kiseki:settings';

/** How long after `g` a digit still picks a tab. */
export const G_WINDOW_MS = 1500;

export type Shortcut =
  | { kind: 'g' }
  | { kind: 'tab'; n: number }
  | { kind: 'edit' }
  | { kind: 'settings' }
  | { kind: 'console' }
  | { kind: 'scheme' }
  | { kind: 'help' };

/** The keys, for the help dialog (and its test: every key listed here is
 *  one `shortcutFor` knows, and none other). */
export const SHORTCUTS: readonly { keys: string[]; what: string }[] = [
  { keys: ['g', '1…9'], what: 'Go to tab 1 to 9 (as listed in the tabs)' },
  { keys: ['e'], what: 'Edit this tab’s layout; again to leave it (with no unsaved change)' },
  { keys: [','], what: 'Open the settings' },
  { keys: ['/'], what: 'Move the typing into the console line (the first Console panel on this tab): Enter there sends what you typed to the printer; Esc leaves the line' },
  { keys: ['d'], what: 'Switch between the light and the dark scheme' },
  { keys: ['?'], what: 'This list' },
];

/** The monitor's keys, listed beside ours (`lib/monitor/hub.svelte.ts`). */
export const MONITOR_KEYS: readonly { keys: string[]; what: string }[] = [
  { keys: ['1', '2', '3', '4'], what: 'Show the last 30 s, 2 min, 10 min or all' },
  { keys: ['space', 'p'], what: 'Pause or follow' },
  { keys: ['-'], what: 'Zoom out' },
  { keys: ['Esc'], what: 'Undo the zoom; elsewhere: close the open box' },
];

/** The shortcut a key press is, if any. `gAt`: when `g` was pressed
 *  (null: not lately); `now`: the event's time. Pure. */
export function shortcutFor(key: string, gAt: number | null, now: number): Shortcut | null {
  if (gAt !== null && now - gAt <= G_WINDOW_MS && /^[1-9]$/.test(key)) return { kind: 'tab', n: Number(key) };
  switch (key) {
    case 'g':
      return { kind: 'g' };
    case 'e':
      return { kind: 'edit' };
    case ',':
      return { kind: 'settings' };
    case '/':
      return { kind: 'console' };
    case 'd':
      return { kind: 'scheme' };
    case '?':
      return { kind: 'help' };
    default:
      return null;
  }
}

/** What the keys do: each is local to this page. */
export interface ShortcutActions {
  /** Shortcuts are on (the setting). */
  on(): boolean;
  /** Show tab `n` (1-based, as listed); false: there is none. */
  tab(n: number): boolean;
  edit(): void;
  settings(): void;
  /** Put the focus in a console's line; false: no console here. */
  console(): boolean;
  scheme(): void;
  help(): void;
}

/** A keydown listener for `window` (added in the capture phase, so a
 *  digit after `g` is taken before the monitor sees it). */
export function shortcutListener(act: ShortcutActions, clock: () => number = () => Date.now()): (e: KeyboardEvent) => void {
  let gAt: number | null = null;
  return (e) => {
    if (!act.on() || !keyIsFree(e) || e.repeat) {
      gAt = null;
      return;
    }
    const now = clock();
    const s = shortcutFor(e.key, gAt, now);
    gAt = null;
    if (!s) return;
    switch (s.kind) {
      case 'g':
        gAt = now;
        return;
      case 'tab':
        // Taken whether or not the tab exists: a digit right after `g`
        // is never also a monitor key.
        e.preventDefault();
        e.stopImmediatePropagation();
        act.tab(s.n);
        return;
      case 'console':
        // Not typed into the field it focuses.
        if (act.console()) e.preventDefault();
        return;
      case 'edit':
        act.edit();
        break;
      case 'settings':
        act.settings();
        break;
      case 'scheme':
        act.scheme();
        break;
      case 'help':
        act.help();
        break;
    }
    e.preventDefault();
  };
}
