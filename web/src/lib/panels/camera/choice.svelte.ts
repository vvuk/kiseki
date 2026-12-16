// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The user's choice to load a camera address the plain way (with the
// browser's cookies, which may include the printer's login): kept in this
// browser only, outside the layout document (`localStorage`
// `kiseki.camera-plain`, a list of addresses), so no layout file, paste,
// restore or copy can carry it: only the user's own click in this browser
// sets it (proposal section 20, "The login cookie").

export const CHOICE_KEY = 'kiseki.camera-plain';
/** The most addresses remembered (the oldest choice goes first). */
export const CHOICE_MAX = 64;

function stored(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(CHOICE_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string').slice(-CHOICE_MAX) : [];
  } catch {
    return [];
  }
}

class CameraChoice {
  private list = $state<string[]>(stored());

  constructor() {
    if (typeof window !== 'undefined')
      window.addEventListener('storage', (e) => {
        if (e.key === null || e.key === CHOICE_KEY) this.list = stored();
      });
  }

  /** The user allowed a plain load of exactly this address. */
  allowed(href: string): boolean {
    return this.list.includes(href);
  }

  /** The user's click: allow (or no longer allow) a plain load of `href`. */
  set(href: string, on: boolean): void {
    const rest = this.list.filter((h) => h !== href);
    this.list = on ? [...rest, href].slice(-CHOICE_MAX) : rest;
    try {
      localStorage.setItem(CHOICE_KEY, JSON.stringify(this.list));
    } catch {
      /* storage unavailable: kept for this page only */
    }
  }

  /** Read the stored list again (tests). */
  reload(): void {
    this.list = stored();
  }
}

export const cameraChoice = new CameraChoice();
