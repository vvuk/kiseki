// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Stage 5: the phone's one column. Moving a panel up or down the column
// (`movePanelInOrder`), the stored fold (`readCollapsed`) and the phone
// heights of the types (`PHONE`).
import { describe, expect, it } from 'vitest';
import { movePanelInOrder } from './doc-ops';
import { defaultDashboard, defaultLayout, readingOrder, settle, type LayoutDoc, type PanelPlace } from './layout';
import { COLLAPSED_MAX, readCollapsed } from './collapse.svelte';
import { PANELS, PHONE } from './registry';

const P = (id: string, x: number, y: number, w: number, h: number): PanelPlace => ({ id, type: 'job', x, y, w, h, view: 'basic', options: {} });
const docWith = (panels: PanelPlace[]): LayoutDoc => {
  const d = defaultLayout();
  d.tabs[0] = { ...d.tabs[0], panels };
  return d;
};
const order = (d: LayoutDoc) => readingOrder(d.tabs[0].panels).map((p) => p.id);
const overlap = (ps: PanelPlace[]) => ps.some((a, i) => ps.some((b, j) => i !== j && a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h));

describe('movePanelInOrder', () => {
  it('swaps a panel with its neighbour in reading order, both ways', () => {
    const d = docWith([P('a', 0, 0, 4, 3), P('b', 4, 0, 4, 3), P('c', 8, 0, 4, 3)]);
    const down = movePanelInOrder(d, 'dashboard', 'a', 1);
    if (!down.ok) throw new Error(down.why);
    expect(order(down.doc)).toEqual(['b', 'a', 'c']);
    const up = movePanelInOrder(d, 'dashboard', 'c', -1);
    if (!up.ok) throw new Error(up.why);
    expect(order(up.doc)).toEqual(['a', 'c', 'b']);
    // The input is not changed.
    expect(order(d)).toEqual(['a', 'b', 'c']);
  });

  it('refuses at the ends and for an unknown panel', () => {
    const d = docWith([P('a', 0, 0, 4, 3), P('b', 4, 0, 4, 3)]);
    expect(movePanelInOrder(d, 'dashboard', 'a', -1).ok).toBe(false);
    expect(movePanelInOrder(d, 'dashboard', 'b', 1).ok).toBe(false);
    expect(movePanelInOrder(d, 'dashboard', 'zz', 1).ok).toBe(false);
  });

  it('refuses a swap the grid undoes, and changes nothing', () => {
    // Reading order a, c, b. b up: b takes c's place (x 6, clamped to 4
    // for its width 8), overlaps a and settles below it again, c goes to
    // b's row at x 0: the order is a, c, b as before.
    const d = docWith([P('a', 0, 0, 6, 1), P('c', 6, 0, 3, 1), P('b', 0, 1, 8, 1)]);
    expect(order(d)).toEqual(['a', 'c', 'b']);
    for (const [id, dir] of [['b', -1], ['c', 1]] as const) {
      const r = movePanelInOrder(d, 'dashboard', id, dir);
      expect(r.ok, `${id} ${dir}`).toBe(false);
      if (!r.ok) expect(r.why).toMatch(/cannot change places/);
    }
    expect(order(d)).toEqual(['a', 'c', 'b']);
  });

  it('panels of different sizes: no overlap after a move, the moved one changes place in the order', () => {
    const d = docWith([P('a', 0, 0, 12, 2), P('b', 0, 2, 4, 6), P('c', 4, 2, 8, 3)]);
    for (const [id, dir] of [['a', 1], ['b', 1], ['c', -1], ['b', -1]] as const) {
      const r = movePanelInOrder(d, 'dashboard', id, dir);
      if (!r.ok) continue;
      const before = order(d).indexOf(id);
      const after = order(r.doc).indexOf(id);
      expect(dir < 0 ? after < before : after > before, `${id} ${dir}`).toBe(true);
      expect(overlap(r.doc.tabs[0].panels), `${id} ${dir}`).toBe(false);
    }
  });

  it('every panel of the shipped Dashboard walks to the end and back without an overlap', () => {
    let d = defaultLayout();
    const ids = defaultDashboard().panels.map((p) => p.id);
    for (const id of ids) {
      for (let i = 0; i < ids.length; i++) {
        const r = movePanelInOrder(d, 'dashboard', id, 1);
        if (!r.ok) break;
        expect(overlap(r.doc.tabs[0].panels)).toBe(false);
        expect(settle(r.doc.tabs[0].panels)).toEqual(r.doc.tabs[0].panels);
        d = r.doc;
      }
    }
    expect(d.tabs[0].panels).toHaveLength(ids.length);
  });
});

describe('readCollapsed', () => {
  it('reads a list of keys, repairs the rest to nothing', () => {
    expect(readCollapsed(JSON.stringify(['dashboard/console', 'monitor/p1']))).toEqual(['dashboard/console', 'monitor/p1']);
    expect(readCollapsed(null)).toEqual([]);
    expect(readCollapsed('{')).toEqual([]);
    expect(readCollapsed('{"a":1}')).toEqual([]);
    expect(readCollapsed(JSON.stringify(['a/b', 3, null, 'a/b', '']))).toEqual(['a/b']);
    const many = Array.from({ length: COLLAPSED_MAX + 5 }, (_, i) => `t/p${i}`);
    expect(readCollapsed(JSON.stringify(many))).toEqual(many.slice(-COLLAPSED_MAX));
  });
});

describe('phone heights', () => {
  it('name real types; fill or cap, between 160 and 800 px', () => {
    const types = new Set(PANELS.map((p) => p.type));
    for (const [t, h] of Object.entries(PHONE)) {
      expect(types.has(t), t).toBe(true);
      const v = 'fill' in h ? h.fill : h.cap;
      expect(v).toBeGreaterThanOrEqual(160);
      expect(v).toBeLessThanOrEqual(800);
      expect(PANELS.find((p) => p.type === t)!.phone).toBe(h);
    }
  });
});
