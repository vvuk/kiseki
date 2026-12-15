// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The active colour scheme: the system setting unless the user chose one
// (the theme menu; kept in this browser's `localStorage`). Canvas code
// reads colours through `cssVar` and redraws when `theme.version` moves.
const media = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;

export type Scheme = 'light' | 'dark';
/** What the user chose: follow the system, or one scheme. */
export type SchemeChoice = 'system' | Scheme;

/** The schemes' names in the menu. */
export const SCHEME_NAMES: Record<Scheme, string> = { light: 'Paper', dark: 'Graphite' };

export const THEME_KEY = 'kiseki.theme';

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
  version = $state(0);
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
  apply(): void {
    document.documentElement.dataset.theme = this.scheme;
    this.version++;
  }
}

export const theme = new Theme();

export function cssVar(name: string): string {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim() || '#888';
}

export const devColor = (i: number) => cssVar(`--dev-${i % 6}`);
export const serColor = (i: number) => cssVar(`--ser-${i % 8}`);
