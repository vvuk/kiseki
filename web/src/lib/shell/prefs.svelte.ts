// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The shell's per-browser settings (`localStorage`): where the tabs are.
// Below 900 px the tabs are a bottom bar whatever this says.
export type TabsAt = 'left' | 'top';

export const TABS_KEY = 'kiseki.tabs';

function stored(): TabsAt {
  try {
    return localStorage.getItem(TABS_KEY) === 'top' ? 'top' : 'left';
  } catch {
    return 'left';
  }
}

export class Prefs {
  tabs = $state<TabsAt>(stored());

  setTabs(at: TabsAt): void {
    this.tabs = at;
    try {
      if (at === 'left') localStorage.removeItem(TABS_KEY);
      else localStorage.setItem(TABS_KEY, at);
    } catch {
      /* storage unavailable: not remembered */
    }
  }
}

export const prefs = new Prefs();
