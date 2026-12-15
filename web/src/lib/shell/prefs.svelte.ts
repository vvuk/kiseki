// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The shell's per-browser settings (`localStorage`): where the tabs are
// (below 900 px the tabs are a bottom bar whatever this says) and which
// actions ask for a confirmation (the settings page that switches them
// is stage 2 part B; until then only the default, on).
export type TabsAt = 'left' | 'top';

export const TABS_KEY = 'kiseki.tabs';
/** `off` when cancelling a job needs no confirmation; absent: it asks. */
export const CONFIRM_CANCEL_KEY = 'kiseki.confirm.cancel';

function confirmCancel(): boolean {
  try {
    return localStorage.getItem(CONFIRM_CANCEL_KEY) !== 'off';
  } catch {
    return true;
  }
}

function stored(): TabsAt {
  try {
    return localStorage.getItem(TABS_KEY) === 'top' ? 'top' : 'left';
  } catch {
    return 'left';
  }
}

export class Prefs {
  tabs = $state<TabsAt>(stored());
  /** Cancel a job only after a second click on "Cancel the job" (the
   *  emergency stop never asks). */
  confirmCancel = $state(confirmCancel());

  setConfirmCancel(on: boolean): void {
    this.confirmCancel = on;
    try {
      if (on) localStorage.removeItem(CONFIRM_CANCEL_KEY);
      else localStorage.setItem(CONFIRM_CANCEL_KEY, 'off');
    } catch {
      /* storage unavailable: not remembered */
    }
  }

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
