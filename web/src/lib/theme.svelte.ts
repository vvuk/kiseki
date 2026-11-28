// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The active colour scheme: the system setting unless forced. Canvas code
// reads colours through `cssVar` and redraws when `theme.version` moves.
const media = typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)') : null;

export type Scheme = 'light' | 'dark';

function stored(): Scheme | null {
  try {
    const v = localStorage.getItem('kiseki.theme');
    return v === 'light' || v === 'dark' ? v : null;
  } catch {
    return null;
  }
}

class Theme {
  forced = $state<Scheme | null>(stored());
  system = $state<Scheme>(media?.matches ? 'dark' : 'light');
  version = $state(0);
  get scheme(): Scheme {
    return this.forced ?? this.system;
  }
  constructor() {
    media?.addEventListener('change', (e) => {
      this.system = e.matches ? 'dark' : 'light';
      this.apply();
    });
  }
  /** Cycle system -> light -> dark -> system. */
  cycle(): void {
    this.forced = this.forced === null ? 'light' : this.forced === 'light' ? 'dark' : null;
    try {
      if (this.forced) localStorage.setItem('kiseki.theme', this.forced);
      else localStorage.removeItem('kiseki.theme');
    } catch {
      /* storage unavailable: not remembered */
    }
    this.apply();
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
