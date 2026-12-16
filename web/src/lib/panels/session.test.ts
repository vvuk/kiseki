// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Whole edit sessions through `LayoutStore` (adopted from the stage 4
// review's fuzz): random sequences of tab steps, panel steps (add,
// remove, move and resize, duplicate, copy to a tab, the advanced view's
// growth), grid changes, imports of mutated files, undo, redo, save then
// reload, cancel and reset. After every step: the document reads back
// with nothing to repair, every panel on the grid, within the limits and
// overlapping none, ids and names unique, the caps, a tab shown, the
// tabs a step did not name unchanged, and an import's preview naming
// every tab it changes; a save reloads as the same text with no notice.
import { describe, expect, it } from 'vitest';
import {
  GRID_PRESETS, TAB_ICONS, addTab, copyPanelTo, deleteTab, duplicatePanel, duplicateTab, moveTab, moveTabTo,
  renameTab, restoreShipped, restoreShippedTab, setTabGrid, setTabIcon, showTab, visibleTabs, type Done,
} from './doc-ops';
import { cellsFor, PANELS_MAX, TABS_MAX, layoutText, parseLayout, placeFree, type LayoutDoc } from './layout';
import { known, PANELS } from './registry';
import { LAYOUT_KEY, LayoutStore, type Storage } from './store.svelte';
import { placesWrong } from './testing/places';

function rng(seed: number) {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
function mem(): Storage & { data: Record<string, string> } {
  const data: Record<string, string> = {};
  return { data, getItem: (k) => data[k] ?? null, setItem: (k, v) => void (data[k] = v) };
}
function problemsOf(d: LayoutDoc): string[] {
  const p = parseLayout(layoutText(d), known);
  if (p.kind !== 'ok') return [`not ok ${p.kind}`];
  const out = [...p.problems];
  if (JSON.stringify(p.doc) !== JSON.stringify(d)) out.push('reparse differs');
  const ids = d.tabs.map((t) => t.id);
  if (new Set(ids).size !== ids.length) out.push('dup tab ids');
  if (d.tabs.length > TABS_MAX) out.push('over tab cap');
  for (const t of d.tabs) {
    if (t.panels.length > PANELS_MAX) out.push('over panel cap');
    const pids = t.panels.map((q) => q.id);
    if (new Set(pids).size !== pids.length) out.push(`dup panel ids ${t.id}`);
  }
  const names = d.tabs.map((t) => t.name.trim().normalize('NFC').toLocaleLowerCase('en'));
  if (new Set(names).size !== names.length) out.push('dup names');
  if (!visibleTabs(d).length) out.push('no visible tab');
  out.push(...placesWrong(d));
  return out;
}
const types = PANELS.map((p) => p.type);
const NAMES = ['Tune', 'tune', 'Monitor', 'Dashboard', 'Calibrate', 'A'.repeat(40), ' Bed ', 'Ölwechsel', 'Garage', 'X (dashboard)', 'Monitor (monitor)', 'T', 'settings', 'Ｔｕｎｅ', 'é', 'é'];

describe('whole edit sessions', () => {
  it('keep the document valid, on the grid and without overlaps, and untouched tabs unchanged', () => {
    const fails: string[] = [];
    const SEEDS = Number(process.env.SESSION_SEEDS ?? 300);
    for (let seed = 1; seed <= SEEDS && fails.length < 15; seed++) {
      const r = rng(seed);
      const pick = <T,>(xs: readonly T[]): T => xs[Math.floor(r() * xs.length)];
      const s = mem();
      let l = new LayoutStore(known, s, null);
      const log: string[] = [];
      for (let k = 0; k < 80; k++) {
        if (!l.editing) l.edit(pick(l.doc.tabs).id);
        const d = l.draftDoc!;
        const t = pick(d.tabs);
        const u = pick(d.tabs);
        const before = new Map(d.tabs.map((x) => [x.id, JSON.stringify(x)]));
        let may = new Set<string>([t.id]);
        const c = Math.floor(r() * 23);
        let name = '';
        const ap = (f: (x: LayoutDoc) => Done) => l.apply(f);
        switch (c) {
          case 0: name = 'add'; may = new Set(); ap((x) => addTab(x, { name: pick(NAMES) + (r() < 0.5 ? '' : String(Math.floor(r() * 9))), icon: pick(TAB_ICONS), grid: pick(GRID_PRESETS).grid })); break;
          case 1: name = 'rename'; ap((x) => renameTab(x, t.id, pick(NAMES))); break;
          case 2: name = 'icon'; ap((x) => setTabIcon(x, t.id, pick(TAB_ICONS))); break;
          case 3: case 4: {
            name = 'grid';
            const cols = pick([1, 2, 3, 5, 7, 12, 13, 24]);
            const rows = r() < 0.5 ? { mode: 'fit' as const, count: pick([1, 2, 3, 5, 8, 12, 48]) } : { mode: 'fixed' as const, px: pick([40, 41, 60, 88, 100, 250, 500, 800]) };
            ap((x) => setTabGrid(x, t.id, { columns: cols, rows, gap: pick([0, 4, 12, 48]) }, known));
            break;
          }
          case 5: name = 'duplicate'; may = new Set(); ap((x) => duplicateTab(x, t.id)); break;
          case 6: name = 'delete'; ap((x) => deleteTab(x, t.id)); break;
          case 7: name = 'show'; ap((x) => showTab(x, t.id)); break;
          case 8: name = 'move'; may = new Set(); ap((x) => (r() < 0.5 ? moveTab(x, t.id, r() < 0.5 ? -1 : 1) : moveTabTo(x, t.id, r() < 0.2 ? null : u.id))); break;
          case 9: name = 'restore'; ap((x) => (r() < 0.7 ? restoreShippedTab(x, t.id) : restoreShipped(x))); may = new Set([t.id, 'dashboard', 'monitor', 'calibrate']); break;
          case 10: { name = 'copyPanel'; if (process.env.SESSION_NOCOPY) break; may = new Set([u.id]); const p = t.panels.length ? pick(t.panels) : null; if (p) ap((x) => copyPanelTo(x, t.id, p.id, u.id, known)); break; }
          case 11: case 12: { name = 'addPanel'; l.edit(t.id); const ty = pick(types); const def = PANELS.find((q) => q.type === ty)!; l.add(ty, r() < 0.5 ? def.sizes.basic : def.sizes.min); break; }
          case 13: { name = 'removePanel'; l.edit(t.id); if (t.panels.length) l.remove(pick(t.panels).id); break; }
          case 14: {
            name = 'placePanel'; l.edit(t.id);
            if (t.panels.length) {
              const p = pick(t.panels);
              const others = t.panels.filter((q) => q.id !== p.id);
              const mn = known(p.type) ? cellsFor(known(p.type)!.min, t.grid) : { w: 1, h: 1 };
              const w = Math.max(Math.min(mn.w, t.grid.columns), Math.min(t.grid.columns, p.w + pick([-1, 0, 1, 3])));
              const pl = placeFree(others, { w, h: Math.max(mn.h, p.h + pick([-1, 0, 2])) }, t.grid.columns);
              l.place([{ id: p.id, ...pl }]);
            }
            break;
          }
          case 15: { name = 'view'; l.edit(t.id); if (t.panels.length) { const p = pick(t.panels); l.setPanel(p.id, { view: p.view === 'basic' ? 'advanced' : 'basic' }, t.id); } break; }
          case 16: {
            name = 'import';
            // A file: some of my tabs mutated, a new tab, names colliding,
            // hidden flags, shipped ids with other names.
            const ft = d.tabs.filter(() => r() < 0.4).map((x) => ({ ...JSON.parse(JSON.stringify(x)), name: r() < 0.5 ? pick(NAMES) : x.name, ...(r() < 0.3 ? { hidden: true } : {}) }));
            ft.push({ id: pick(['garage', 'tune', 'dashboard', 'monitor', 'x' + k]), name: pick(NAMES), icon: 'box', grid: pick(GRID_PRESETS).grid, panels: [] });
            const pr = l.previewImport(JSON.stringify({ v: 3, tabs: ft }));
            may = new Set(ft.map((x) => x.id));
            if ('plan' in pr) {
              // The preview must name every tab it changes.
              const named = new Set([...pr.plan.added, ...pr.plan.replaced].map((x) => x.id));
              for (const x of pr.plan.doc.tabs) if (before.get(x.id) !== JSON.stringify(x) && !named.has(x.id)) { fails.push(`seed ${seed} step ${k}: import changed ${x.id} not in preview`); if (process.env.SESSION_DUMP) console.log(JSON.stringify({ file: ft.map((y: {id:string;name:string;hidden?:boolean}) => [y.id, y.name, y.hidden]), before: d.tabs.map((y) => [y.id, y.name, y.hidden]), after: pr.plan.doc.tabs.map((y) => [y.id, y.name, y.hidden]), plan: { a: pr.plan.added, r: pr.plan.replaced, s: pr.plan.same, p: pr.plan.problems } })); }
              l.applyImport(pr.plan);
            }
            break;
          }
          case 17: name = 'undo'; may = new Set(d.tabs.map((x) => x.id)); l.undo(); break;
          case 18: name = 'redo'; may = new Set(d.tabs.map((x) => x.id)); l.redo(); break;
          case 19: {
            name = 'save';
            const draft = layoutText(l.draftDoc!);
            const res = l.save();
            if (!res.ok) fails.push(`seed ${seed} step ${k}: save refused ${res.message}`);
            const l2 = new LayoutStore(known, s, null);
            if (l2.notice) fails.push(`seed ${seed} step ${k}: reload notice ${l2.notice}`);
            if (layoutText(l2.doc) !== draft) fails.push(`seed ${seed} step ${k}: reload differs`);
            if (s.data[LAYOUT_KEY] !== draft) fails.push(`seed ${seed} step ${k}: stored differs from draft`);
            l = l2;
            break;
          }
          case 20: name = 'cancel'; { const st = layoutText(l.doc); l.cancel(); if (layoutText(l.doc) !== st) fails.push(`seed ${seed} step ${k}: cancel changed doc`); } break;
          case 21: { name = 'reset'; l.edit(t.id); l.reset(t.id); break; }
          case 22: { name = 'duplicatePanel'; const p = t.panels.length ? pick(t.panels) : null; if (p) ap((x) => duplicatePanel(x, t.id, p.id, known)); break; }
        }
        log.push(name);
        const now = l.shown;
        const pr = problemsOf(now);
        if (pr.length) { fails.push(`seed ${seed} step ${k} ${name} [${log.slice(-6).join(',')}]: ${pr.join(' | ').slice(0, 300)}`); break; }
        if (l.editing && !['undo', 'redo'].includes(name)) {
          for (const [id, txt] of before) {
            const a = now.tabs.find((x) => x.id === id);
            if (!a && !(name === 'delete' && may.has(id)) && !(name === 'import')) fails.push(`seed ${seed} step ${k} ${name}: lost tab ${id}`);
            if (a && !may.has(id) && JSON.stringify(a) !== txt) fails.push(`seed ${seed} step ${k} ${name}: changed untouched ${id}`);
          }
          if (name === 'import') for (const id of before.keys()) if (!now.tabs.some((x) => x.id === id)) fails.push(`seed ${seed} step ${k}: import lost ${id}`);
        }
      }
    }
    expect(fails).toEqual([]);
  }, 120_000);
});
