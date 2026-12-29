// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What a panel puts in its frame's header: its line (a count, the
// directory shown; `Aside.svelte`) and its icon buttons
// (`HeadActions.svelte`). The frame provides the slot.
import { getContext, setContext, type Snippet } from 'svelte';

export class AsideSlot {
  snippet = $state.raw<Snippet | null>(null);
  /** The panel's own buttons (`class="icon"`), before the frame's; never
   *  dropped for want of room, so keep them to one or two. */
  actions = $state.raw<Snippet | null>(null);
}

const KEY = Symbol('kiseki.panel-aside');

export function provideAside(slot: AsideSlot): void {
  setContext(KEY, slot);
}

/** The frame's slot, or null outside a frame. */
export function useAside(): AsideSlot | null {
  return getContext<AsideSlot | undefined>(KEY) ?? null;
}

const ITEM = '.pair, .stat, [data-aside-item]';

/** Show as many whole items of the header aside `a` as fit in `free` px,
 *  dropping them from the end (an item: `.pair`, `.stat` or
 *  `[data-aside-item]`; without any, the whole aside is one); a group
 *  (`.pair-group`) whose items are all dropped goes with them. Never a cut
 *  word: false when not even the first item fits (the frame then hides
 *  the aside). The full text goes in its title while something is
 *  dropped. `room`: the aside's own width as laid out (it shrinks with
 *  its content, so the loop converges); `need`: its content's width
 *  (tests pass their own). */
export function fitAside(a: HTMLElement | null, room: () => number = () => a?.clientWidth ?? 0, need: () => number = () => a?.scrollWidth ?? 0): boolean {
  if (!a) return true;
  // Measured as shown, also while the frame hides it (`display: none`
  // reads 0): set inline for this synchronous pass only.
  const was = a.style.display;
  a.style.display = 'block';
  try {
    return fit(a, room, need);
  } finally {
    a.style.display = was;
  }
}

function fit(a: HTMLElement, room: () => number, need: () => number): boolean {
  const all = [...a.querySelectorAll<HTMLElement>(ITEM)];
  const items = all.filter((e) => !all.some((o) => o !== e && e.contains(o)));
  const groups = [...a.querySelectorAll<HTMLElement>('.pair-group')];
  for (const e of [...items, ...groups]) e.removeAttribute('data-aside-cut');
  let k = items.length;
  while (need() > room() + 0.5 && k > 0) {
    items[--k].setAttribute('data-aside-cut', '');
    for (const g of groups)
      if (g.contains(items[k]) && [...g.querySelectorAll(ITEM)].every((x) => x.hasAttribute('data-aside-cut'))) g.setAttribute('data-aside-cut', '');
  }
  const fits = need() <= room() + 0.5 && (items.length === 0 || k > 0);
  a.title = k < items.length || !fits ? (a.textContent ?? '').replace(/\s+/g, ' ').trim() : '';
  return fits;
}
