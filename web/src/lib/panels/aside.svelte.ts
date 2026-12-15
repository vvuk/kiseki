// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A panel's line in its frame's header (a count, the directory shown):
// the frame provides the slot, `Aside.svelte` fills it.
import { getContext, setContext, type Snippet } from 'svelte';

export class AsideSlot {
  snippet = $state.raw<Snippet | null>(null);
}

const KEY = Symbol('kiseki.panel-aside');

export function provideAside(slot: AsideSlot): void {
  setContext(KEY, slot);
}

/** The frame's slot, or null outside a frame. */
export function useAside(): AsideSlot | null {
  return getContext<AsideSlot | undefined>(KEY) ?? null;
}
