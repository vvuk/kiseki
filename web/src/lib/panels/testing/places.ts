// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// For the layout tests: what is wrong with a document's panel places.
import { H_MAX, Y_MAX, type LayoutDoc } from '../layout';

/** What is wrong with the panels' places: off the grid, past the limits,
 *  overlapping (review finding 4). */
export function placesWrong(d: LayoutDoc): string[] {
  const out: string[] = [];
  for (const t of d.tabs) {
    for (const p of t.panels) {
      if (![p.x, p.y, p.w, p.h].every(Number.isInteger)) out.push(`${t.id}/${p.id}: not whole cells`);
      if (p.x < 0 || p.w < 1 || p.x + p.w > t.grid.columns) out.push(`${t.id}/${p.id}: off the ${t.grid.columns} columns`);
      if (p.y < 0 || p.y > Y_MAX || p.h < 1 || p.h > H_MAX) out.push(`${t.id}/${p.id}: past the limits (y ${p.y}, h ${p.h})`);
    }
    t.panels.forEach((a, i) =>
      t.panels.slice(i + 1).forEach((b) => {
        if (a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h) out.push(`${t.id}: ${a.id} overlaps ${b.id}`);
      }),
    );
  }
  return out;
}
