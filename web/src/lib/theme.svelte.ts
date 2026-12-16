// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The appearance: the colour scheme (the system setting unless the user
// chose one), the accent, the density and motion (stage 4), each kept in
// this browser's `localStorage`; nothing here throws. Canvas code reads
// colours through `cssVar` and redraws when `theme.version` moves.
const media = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;

export type Scheme = 'light' | 'dark';
/** What the user chose: follow the system, or one scheme. */
export type SchemeChoice = 'system' | Scheme;

/** The schemes' names in the menu. */
export const SCHEME_NAMES: Record<Scheme, string> = { light: 'Paper', dark: 'Graphite' };

export const THEME_KEY = 'kiseki.theme';
export const ACCENT_KEY = 'kiseki.accent';
export const DENSITY_KEY = 'kiseki.density';
export const MOTION_KEY = 'kiseki.motion';

/** The accents (`theme.css`, `data-accent`): `blue` is the default (no
 *  attribute). Tuned per scheme; measured in `theme.test.ts`. */
export const ACCENTS = ['blue', 'violet', 'teal', 'magenta', 'slate'] as const;
export type Accent = (typeof ACCENTS)[number];
export const ACCENT_NAMES: Record<Accent, string> = { blue: 'Blue', violet: 'Violet', teal: 'Teal', magenta: 'Magenta', slate: 'Slate' };
export type Density = 'comfortable' | 'compact';
/** Motion: follow the system's "reduce motion", or always reduce, or
 *  never. */
export type Motion = 'system' | 'reduce' | 'full';

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function write(key: string, v: string | null): void {
  try {
    if (v === null) localStorage.removeItem(key);
    else localStorage.setItem(key, v);
  } catch {
    /* storage unavailable: not remembered */
  }
}
const storedAccent = (): Accent => {
  const v = read(ACCENT_KEY);
  return (ACCENTS as readonly string[]).includes(v ?? '') ? (v as Accent) : 'blue';
};
const storedDensity = (): Density => (read(DENSITY_KEY) === 'compact' ? 'compact' : 'comfortable');
const storedMotion = (): Motion => {
  const v = read(MOTION_KEY);
  return v === 'reduce' || v === 'full' ? v : 'system';
};
const reduceMedia = typeof matchMedia === 'function' ? matchMedia('(prefers-reduced-motion: reduce)') : null;

function stored(): Scheme | null {
  try {
    const v = localStorage.getItem(THEME_KEY);
    return v === 'light' || v === 'dark' ? v : null;
  } catch {
    return null;
  }
}

export class Theme {
  forced = $state<Scheme | null>(stored());
  system = $state<Scheme>(media?.matches ? 'dark' : 'light');
  accent = $state<Accent>(storedAccent());
  density = $state<Density>(storedDensity());
  motion = $state<Motion>(storedMotion());
  systemReduce = $state(reduceMedia?.matches ?? false);
  version = $state(0);
  /** Motion is reduced here (chosen, or the system's). */
  get reduceMotion(): boolean {
    return this.motion === 'reduce' || (this.motion === 'system' && this.systemReduce);
  }
  get scheme(): Scheme {
    return this.forced ?? this.system;
  }
  /** The menu's choice. */
  get choice(): SchemeChoice {
    return this.forced ?? 'system';
  }
  constructor() {
    media?.addEventListener('change', (e) => {
      this.system = e.matches ? 'dark' : 'light';
      this.apply();
    });
    reduceMedia?.addEventListener?.('change', (e) => (this.systemReduce = e.matches));
    // Another tab of this browser changed the appearance: follow it.
    if (typeof window !== 'undefined')
      window.addEventListener('storage', (e) => {
        if (e.key !== null && ![THEME_KEY, ACCENT_KEY, DENSITY_KEY, MOTION_KEY].includes(e.key)) return;
        this.forced = stored();
        this.accent = storedAccent();
        this.density = storedDensity();
        this.motion = storedMotion();
        this.apply();
      });
  }
  setAccent(a: Accent): void {
    this.accent = (ACCENTS as readonly string[]).includes(a) ? a : 'blue';
    write(ACCENT_KEY, this.accent === 'blue' ? null : this.accent);
    this.apply();
  }
  setDensity(d: Density): void {
    this.density = d === 'compact' ? 'compact' : 'comfortable';
    write(DENSITY_KEY, this.density === 'compact' ? 'compact' : null);
    this.apply();
  }
  setMotion(m: Motion): void {
    this.motion = m === 'reduce' || m === 'full' ? m : 'system';
    write(MOTION_KEY, this.motion === 'system' ? null : this.motion);
    this.apply();
  }
  /** Light to dark or back (a shortcut): forces the other scheme. */
  toggle(): void {
    this.set(this.scheme === 'dark' ? 'light' : 'dark');
  }
  /** Use `c` from now on, in this browser. */
  set(c: SchemeChoice): void {
    this.forced = c === 'system' ? null : c;
    try {
      if (this.forced) localStorage.setItem(THEME_KEY, this.forced);
      else localStorage.removeItem(THEME_KEY);
    } catch {
      /* storage unavailable: not remembered */
    }
    this.apply();
  }
  /** Cycle system -> light -> dark -> system. */
  cycle(): void {
    this.set(this.forced === null ? 'light' : this.forced === 'light' ? 'dark' : 'system');
  }
  /** Put the choices on `<html>` (the tokens follow; canvas code redraws
   *  on `version`). */
  apply(): void {
    const d = document.documentElement.dataset;
    d.theme = this.scheme;
    if (this.accent === 'blue') delete d.accent;
    else d.accent = this.accent;
    if (this.density === 'compact') d.density = 'compact';
    else delete d.density;
    if (this.motion === 'system') delete d.motion;
    else d.motion = this.motion;
    this.version++;
  }
}

export const theme = new Theme();

export function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || '#888';
}

export const devColor = (i: number) => cssVar(`--dev-${i % 6}`);
export const serColor = (i: number) => cssVar(`--ser-${i % 8}`);
