// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The id of the layout tab a panel is on (`TabPage.svelte` provides it):
// panels that share something per tab (the monitor's time view) key it
// by this. Outside a tab (a popover, a test): ''.
import { getContext, setContext } from 'svelte';

const KEY = Symbol('kiseki.tab');

export function provideTab(id: string): void {
  setContext(KEY, id);
}

export function useTab(): string {
  return getContext<string | undefined>(KEY) ?? '';
}

export function tabContext(id: string): [symbol, string] {
  return [KEY, id];
}
