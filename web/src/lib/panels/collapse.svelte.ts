// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Which panels are collapsed in the one column of a phone (a tap on the
// panel's title folds it to its header). Kept in this browser
// (`localStorage` `kiseki.collapsed`: a JSON list of `tab/panel` keys, at
// most COLLAPSED_MAX, the newest kept); stored text that is not such a
// list reads as nothing collapsed. Above 900 px no panel is collapsed
// (the grid's sizes are the user's), the choice is kept for the phone.

export const COLLAPSED_KEY = 'kiseki.collapsed';
export const COLLAPSED_MAX = 200;

export const collapseKey = (tab: string, panel: string): string => `${tab}/${panel}`;

/** The stored list, repaired: strings only, no repeats, the newest
 *  COLLAPSED_MAX. */
export function readCollapsed(text: string | null): string[] {
  if (!text) return [];
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return [];
  }
  if (!Array.isArray(v)) return [];
  const keys = v.filter((k, i): k is string => typeof k === 'string' && k.length > 0 && k.length <= 80 && v.indexOf(k) === i);
  return keys.slice(-COLLAPSED_MAX);
}

class Collapsed {
  keys = $state<string[]>([]);

  constructor() {
    this.load();
    if (typeof window !== 'undefined')
      window.addEventListener('storage', (e) => {
        if (e.key === COLLAPSED_KEY) this.load();
      });
  }

  load(): void {
    let text: string | null;
    try {
      text = typeof localStorage === 'undefined' ? null : localStorage.getItem(COLLAPSED_KEY);
    } catch {
      text = null;
    }
    this.keys = readCollapsed(text);
  }

  has(tab: string, panel: string): boolean {
    return this.keys.includes(collapseKey(tab, panel));
  }

  set(tab: string, panel: string, on: boolean): void {
    const k = collapseKey(tab, panel);
    const rest = this.keys.filter((x) => x !== k);
    this.keys = (on ? [...rest, k] : rest).slice(-COLLAPSED_MAX);
    try {
      localStorage.setItem(COLLAPSED_KEY, JSON.stringify(this.keys));
    } catch {
      // Storage off or full: the fold holds for this page only.
    }
  }
}

/** The page's one record of collapsed panels. */
export const collapsed = new Collapsed();
