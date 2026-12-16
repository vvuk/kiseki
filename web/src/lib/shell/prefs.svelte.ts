// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The shell's per-browser settings (`localStorage`; the settings dialog,
// `Settings.svelte`, switches them): where the tabs are (below 900 px the
// tabs are a bottom bar whatever this says), which actions ask for a
// confirmation (each on by default; the emergency stop never asks and has
// no setting), and the touch slider lock. Stored values that are not
// understood read as the default; nothing here throws.
export type TabsAt = 'left' | 'top';

export const TABS_KEY = 'kiseki.tabs';

/** The actions that ask before they act. */
export type ConfirmAction = 'cancel' | 'delete' | 'exclude' | 'allOff' | 'machine';

/** `localStorage` key per action: `off` when it needs no confirmation;
 *  anything else (or absent): it asks. `kiseki.confirm.cancel` is stage
 *  2 part A's key. */
export const CONFIRM_KEYS: Record<ConfirmAction, string> = {
  cancel: 'kiseki.confirm.cancel',
  delete: 'kiseki.confirm.delete',
  exclude: 'kiseki.confirm.exclude',
  allOff: 'kiseki.confirm.alloff',
  machine: 'kiseki.confirm.machine',
};
/** Kept for part A's callers and tests. */
export const CONFIRM_CANCEL_KEY = CONFIRM_KEYS.cancel;

/** The confirmations in the settings' words, in their order there. */
export const CONFIRM_LABELS: [ConfirmAction, string, string][] = [
  ['cancel', 'Cancel a job', 'Job panel'],
  ['delete', 'Delete a file', 'Files panel'],
  ['exclude', 'Exclude an object', 'Objects panel'],
  ['allOff', 'All heaters off', 'Temperatures panel'],
  ['machine', 'Reconnect, reload config, clear the queue, abort', 'Machine panel and its popover'],
];

/** The touch slider lock: `auto` is on where the main pointer is coarse
 *  (a touch screen), `on` and `off` force it. */
export type SliderLock = 'auto' | 'on' | 'off';
export const SLIDER_LOCK_KEY = 'kiseki.sliderlock';
/** The keyboard shortcuts (`shortcuts.ts`): on unless set to `off`. */
export const SHORTCUTS_KEY = 'kiseki.shortcuts';
/** The first-run hint (`FirstRun.svelte`): `seen` once dismissed. */
export const HINT_KEY = 'kiseki.hint';
/** An unlocked slider locks again this long after its last use. */
export const SLIDER_RELOCK_MS = 5000;

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string | null): void {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    /* storage unavailable: not remembered */
  }
}

function storedConfirms(): Record<ConfirmAction, boolean> {
  const out = {} as Record<ConfirmAction, boolean>;
  for (const [k, key] of Object.entries(CONFIRM_KEYS) as [ConfirmAction, string][]) out[k] = read(key) !== 'off';
  return out;
}

function storedLock(): SliderLock {
  const v = read(SLIDER_LOCK_KEY);
  return v === 'on' || v === 'off' ? v : 'auto';
}

/** The main pointer is coarse (a finger). */
function coarse(): boolean {
  try {
    return typeof matchMedia === 'function' && matchMedia('(pointer: coarse)').matches;
  } catch {
    return false;
  }
}

export class Prefs {
  tabs = $state<TabsAt>(read(TABS_KEY) === 'top' ? 'top' : 'left');
  confirms = $state<Record<ConfirmAction, boolean>>(storedConfirms());
  sliderLock = $state<SliderLock>(storedLock());
  shortcuts = $state(read(SHORTCUTS_KEY) !== 'off');
  /** The first-run hint was dismissed in this browser. */
  hintSeen = $state(read(HINT_KEY) === 'seen');
  /** The device's main pointer is coarse (`auto` follows it; followed
   *  when it changes: a 2-in-1 docked or undocked). */
  coarse = $state(coarse());

  constructor() {
    if (typeof window === 'undefined') return;
    try {
      const mq = typeof matchMedia === 'function' ? matchMedia('(pointer: coarse)') : null;
      mq?.addEventListener?.('change', () => (this.coarse = coarse()));
    } catch {
      /* no media queries: read once */
    }
    // Another tab of this browser changed a setting: follow it.
    window.addEventListener('storage', (e) => {
      if (e.key === null || e.key.startsWith('kiseki.confirm.')) this.confirms = storedConfirms();
      if (e.key === null || e.key === SLIDER_LOCK_KEY) this.sliderLock = storedLock();
      if (e.key === null || e.key === TABS_KEY) this.tabs = read(TABS_KEY) === 'top' ? 'top' : 'left';
      if (e.key === null || e.key === SHORTCUTS_KEY) this.shortcuts = read(SHORTCUTS_KEY) !== 'off';
      if (e.key === null || e.key === HINT_KEY) this.hintSeen = read(HINT_KEY) === 'seen';
    });
  }

  /** Cancel a job only after a second click on "Cancel the job". */
  get confirmCancel(): boolean {
    return this.confirms.cancel;
  }

  setConfirmCancel(on: boolean): void {
    this.setConfirm('cancel', on);
  }

  /** Whether `action` asks first. */
  confirm(action: ConfirmAction): boolean {
    return this.confirms[action];
  }

  setConfirm(action: ConfirmAction, on: boolean): void {
    this.confirms = { ...this.confirms, [action]: on };
    write(CONFIRM_KEYS[action], on ? null : 'off');
  }

  /** Sliders need a tap to unlock before they move. */
  get lockSliders(): boolean {
    return this.sliderLock === 'on' || (this.sliderLock === 'auto' && this.coarse);
  }

  setSliderLock(v: SliderLock): void {
    this.sliderLock = v;
    write(SLIDER_LOCK_KEY, v === 'auto' ? null : v);
  }

  setShortcuts(on: boolean): void {
    this.shortcuts = on;
    write(SHORTCUTS_KEY, on ? null : 'off');
  }

  /** Dismiss the first-run hint for good in this browser (`false`
   *  shows it again). */
  setHintSeen(seen: boolean): void {
    this.hintSeen = seen;
    write(HINT_KEY, seen ? 'seen' : null);
  }

  setTabs(at: TabsAt): void {
    this.tabs = at;
    write(TABS_KEY, at === 'left' ? null : at);
  }
}

export const prefs = new Prefs();
