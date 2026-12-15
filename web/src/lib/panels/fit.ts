// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Row height of a grid: `fixed` rows are as the document says; `fit`
// rows divide the height under the top bar (what is left of the window
// below the grid's top edge) into `count` rows, recomputed on resize,
// and fall back to 40 px rows and a scrolling tab when that is less.
import { ROW_PX_MIN, type Rows } from './layout';

/** The row height, px, and whether the tab scrolls because of the minimum. */
export function rowHeight(rows: Rows, avail: number, min = ROW_PX_MIN): { px: number; scrolls: boolean } {
  if (rows.mode === 'fixed') return { px: rows.px, scrolls: false };
  const px = Math.floor(Math.max(0, avail) / Math.max(1, rows.count));
  return px < min ? { px: min, scrolls: true } : { px, scrolls: false };
}

/** The height available to a `fit` grid whose top edge is at `top` (px
 *  from the window's top) in a window `height` high, less `bottom` (the
 *  bottom tab bar, the content's padding). */
export function availHeight(height: number, top: number, bottom: number): number {
  return Math.max(0, height - top - bottom);
}
