// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The stage 4 operations on the layout document (`doc-ops.ts`) and the
// edit session's undo and redo: each operation alone, then random
// sequences of them, after which the document still reads back without
// a repair, ids are unique, the caps hold and no tab the operation did
// not name changed.
import { describe, expect, it } from 'vitest';
import {
  GRID_PRESETS,
  TAB_ICONS,
  addTab,
  copyPanelTo,
  deleteTab,
  duplicatePanel,
  duplicateTab,
  gridWarnings,
  moveTab,
  moveTabTo,
  newTabId,
  oneTabDoc,
  planImport,
  renameTab,
  restoreShipped,
  restoreShippedTab,
  setTabGrid,
  setTabIcon,
  showTab,
  tabNameWhy,
  visibleTabs,
  type Done,
} from './doc-ops';
import { PANELS_MAX, TABS_MAX, cellsFor, defaultDashboard, defaultLayout, defaultMonitor, layoutText, parseLayout, placeFree, placeNew, settle, validPanel, withView, type LayoutDoc, type TabLayout } from './layout';
import { known, PANELS } from './registry';
import { LAYOUT_KEY, LayoutStore, UNDO_MAX, type Storage } from './store.svelte';
import { missingTab, routeFor, tabRoutes } from '../../routes';
import { placesWrong } from './testing/places';

const ok = (r: Done): LayoutDoc => {
  if (!r.ok) throw new Error(r.why);
  return r.doc;
};
const grid = GRID_PRESETS[0].grid;
const byId = (d: LayoutDoc) => new Map(d.tabs.map((t) => [t.id, JSON.stringify(t)]));

/** The document reads back as it is: valid, nothing to repair. */
function valid(d: LayoutDoc) {
  const p = parseLayout(layoutText(d), known);
  if (p.kind !== 'ok') throw new Error(`not ok: ${p.kind}`);
  expect(p.problems).toEqual([]);
  expect(p.doc).toEqual(d);
  const ids = d.tabs.map((t) => t.id);
  expect(new Set(ids).size).toBe(ids.length);
  expect(d.tabs.length).toBeLessThanOrEqual(TABS_MAX);
  for (const t of d.tabs) {
    expect(t.panels.length).toBeLessThanOrEqual(PANELS_MAX);
    const pids = t.panels.map((p) => p.id);
    expect(new Set(pids).size).toBe(pids.length);
  }
  const names = d.tabs.map((t) => t.name.trim().toLowerCase());
  expect(new Set(names).size).toBe(names.length);
  expect(visibleTabs(d).length).toBeGreaterThan(0);
  // Said outright (a repair on reading would also show them): on the
  // grid, within the limits, no two panels overlapping.
  expect(placesWrong(d)).toEqual([]);
}


describe('tab names', () => {
  const d = defaultLayout();
  it('refuses empty, too long, control characters and a name in use (trimmed, case-folded)', () => {
    expect(tabNameWhy('', d)).toBe('A tab needs a name.');
    expect(tabNameWhy('   ', d)).toBe('A tab needs a name.');
    expect(tabNameWhy('x'.repeat(32), d)).toBeNull();
    expect(tabNameWhy('x'.repeat(33), d)).toBe('A tab name is at most 32 characters.');
    expect(tabNameWhy(`  ${'x'.repeat(32)}  `, d)).toBeNull();
    expect(tabNameWhy('Tu\u0007ne', d)).toBe('A tab name cannot hold control characters.');
    expect(tabNameWhy('Tune\n', d)).toBe('A tab name cannot hold control characters.');
    expect(tabNameWhy('Tu\u0085ne', d)).toBe('A tab name cannot hold control characters.');
    expect(tabNameWhy(' monitor ', d)).toBe('Another tab is called “Monitor”.');
    expect(tabNameWhy('DASHBOARD', d)).toBe('Another tab is called “Dashboard”.');
    // Its own name is free for the tab itself (a rename to another case).
    expect(tabNameWhy('MONITOR', d, 'monitor')).toBeNull();
    expect(tabNameWhy('Monitor', d, 'dashboard')).not.toBeNull();
    // A hidden tab's name counts.
    const h = ok(deleteTab(d, 'monitor'));
    expect(tabNameWhy('Monitor', h)).toBe('Another tab is called “Monitor” (hidden).');
    expect(tabNameWhy('Tune', d)).toBeNull();
  });

  it('makes ids from names: slugs, unique, never an old path', () => {
    expect(newTabId('Tune', defaultLayout())).toBe('tune');
    expect(newTabId('  Bed & Mesh!! ', defaultLayout())).toBe('bed-mesh');
    expect(newTabId('Größe', defaultLayout())).toBe('grosse');
    expect(newTabId('温度', defaultLayout())).toBe('tab');
    expect(newTabId('Monitor', defaultLayout())).toBe('monitor-2');
    expect(newTabId('Control', defaultLayout())).toBe('control-2');
    expect(newTabId('calibration', defaultLayout())).toBe('calibration-2');
    expect(newTabId('x'.repeat(80), defaultLayout()).length).toBeLessThanOrEqual(32);
  });
});

describe('tab operations', () => {
  it('adds a tab with a name, icon and grid; its id stays across renames and its address works', () => {
    const r = addTab(defaultLayout(), { name: ' Tune ', icon: 'gauge', grid: GRID_PRESETS[2].grid });
    expect(r.ok && r.id).toBe('tune');
    const d = ok(r);
    expect(d.tabs.at(-1)).toEqual({ id: 'tune', name: 'Tune', icon: 'gauge', grid: { columns: 2, rows: { mode: 'fixed', px: 500 }, gap: 12 }, panels: [] });
    valid(d);
    const d2 = ok(renameTab(d, 'tune', 'Tuning'));
    expect(d2.tabs.at(-1)!.id).toBe('tune');
    expect(d2.tabs.at(-1)!.name).toBe('Tuning');
    const routes = tabRoutes(d2);
    expect(routeFor(routes, '/tune').label).toBe('Tuning');
    expect(routeFor(routes, '/t/tune').label).toBe('Tuning');
    expect(missingTab(routes, '/t/tune')).toBeNull();
    // Old addresses still lead to the shipped tabs; an unknown id is said.
    expect(routeFor(routes, '/control').layout).toBe('dashboard');
    expect(routeFor(routes, '/calibration').layout).toBe('calibrate');
    expect(routeFor(routes, '/monitor').layout).toBe('monitor');
    expect(missingTab(routes, '/nope')).toBe('nope');
    expect(missingTab(routes, '/t/nope')).toBe('t/nope');
    expect(routeFor(routes, '/nope').layout).toBe('dashboard');
    // An unknown icon is the grid; a bad grid is clamped.
    const d3 = ok(addTab(d, { name: 'X', icon: 'evil', grid: { columns: 99, rows: { mode: 'fit', count: 0 }, gap: -1 } }));
    expect(d3.tabs.at(-1)).toMatchObject({ icon: 'layout-grid', grid: { columns: 24, rows: { mode: 'fit', count: 1 }, gap: 0 } });
    // Refused: a taken name, the cap.
    expect(addTab(d, { name: 'tune', icon: 'gauge', grid })).toEqual({ ok: false, why: 'Another tab is called “Tune”.' });
    let full = defaultLayout();
    for (let i = 0; full.tabs.length < TABS_MAX; i++) full = ok(addTab(full, { name: `T${i}`, icon: 'box', grid }));
    expect(addTab(full, { name: 'One more', icon: 'box', grid })).toEqual({ ok: false, why: 'At most 16 tabs (hidden ones count): delete one first.' });
    expect(duplicateTab(full, 'dashboard').ok).toBe(false);
    valid(full);
  });

  it('adds after a given tab', () => {
    const d = ok(addTab(defaultLayout(), { name: 'Mid', icon: 'box', grid, after: 'dashboard' }));
    expect(d.tabs.map((t) => t.id)).toEqual(['dashboard', 'mid', 'monitor', 'calibrate']);
  });

  it('renames and sets icons only on the tab named', () => {
    const d = defaultLayout();
    const r = ok(renameTab(d, 'monitor', 'Scope'));
    expect(r.tabs.map((t) => t.name)).toEqual(['Dashboard', 'Scope', 'Calibrate']);
    expect(renameTab(d, 'monitor', 'calibrate')).toEqual({ ok: false, why: 'Another tab is called “Calibrate”.' });
    expect(renameTab(d, 'nope', 'X')).toEqual({ ok: false, why: 'No tab nope.' });
    const i = ok(setTabIcon(d, 'calibrate', 'wrench'));
    expect(i.tabs[2].icon).toBe('wrench');
    expect(ok(setTabIcon(d, 'calibrate', 'nonsense')).tabs[2].icon).toBe('layout-grid');
    expect(i.tabs.slice(0, 2)).toEqual(d.tabs.slice(0, 2));
  });

  it('duplicates a tab with its grid and panels under a new id and name', () => {
    const d = defaultLayout();
    const r = duplicateTab(d, 'dashboard');
    expect(r.ok && r.id).toBe('dashboard-copy');
    const d2 = ok(r);
    expect(d2.tabs[1]).toEqual({ ...defaultDashboard(), id: 'dashboard-copy', name: 'Dashboard copy' });
    const d3 = ok(duplicateTab(d2, 'dashboard'));
    expect(d3.tabs[1].name).toBe('Dashboard copy 2');
    // A hidden tab's copy is shown.
    const h = ok(deleteTab(d, 'monitor'));
    expect(ok(duplicateTab(h, 'monitor')).tabs[2].hidden).toBeUndefined();
    // A long name is shortened to make room.
    const long = ok(addTab(d, { name: 'y'.repeat(32), icon: 'box', grid }));
    expect(ok(duplicateTab(long, long.tabs.at(-1)!.id)).tabs.at(-1)!.name).toBe(`${'y'.repeat(27)} copy`);
    valid(d3);
  });

  it('deletes a user tab, hides a shipped one, keeps the last shown and names the neighbour', () => {
    let d = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'box', grid, after: 'dashboard' }));
    const r = deleteTab(d, 'tune');
    expect(r.ok && r.next).toBe('monitor');
    expect(ok(r).tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate']);
    // The last tab: its neighbour before it.
    const last = deleteTab(d, 'calibrate');
    expect(last.ok && last.next).toBe('monitor');
    const hidden = ok(last);
    expect(hidden.tabs.find((t) => t.id === 'calibrate')).toMatchObject({ hidden: true, panels: defaultLayout().tabs[2].panels });
    expect(visibleTabs(hidden).map((t) => t.id)).toEqual(['dashboard', 'tune', 'monitor']);
    expect(ok(showTab(hidden, 'calibrate'))).toEqual(d);
    d = ok(deleteTab(ok(deleteTab(defaultLayout(), 'monitor')), 'calibrate'));
    expect(deleteTab(d, 'dashboard')).toEqual({ ok: false, why: 'The last tab shown stays: add another first.' });
    // A hidden shipped tab hidden again: no change (and still valid).
    valid(ok(deleteTab(d, 'monitor')));
    expect(deleteTab(d, 'nope').ok).toBe(false);
  });

  it('moves tabs among those shown, by one place or to a drop point', () => {
    const d = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'box', grid }));
    expect(ok(moveTab(d, 'tune', -1)).tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'tune', 'calibrate']);
    expect(moveTab(d, 'tune', 1)).toEqual({ ok: false, why: 'Already the last tab.' });
    expect(moveTab(d, 'dashboard', -1)).toEqual({ ok: false, why: 'Already the first tab.' });
    // A hidden tab between is stepped over and keeps its place.
    const h = ok(deleteTab(d, 'calibrate'));
    expect(ok(moveTab(h, 'tune', -1)).tabs.map((t) => t.id)).toEqual(['dashboard', 'tune', 'calibrate', 'monitor']);
    expect(ok(moveTabTo(d, 'tune', 'dashboard')).tabs.map((t) => t.id)).toEqual(['tune', 'dashboard', 'monitor', 'calibrate']);
    expect(ok(moveTabTo(d, 'dashboard', null)).tabs.map((t) => t.id)).toEqual(['monitor', 'calibrate', 'tune', 'dashboard']);
    expect(ok(moveTabTo(d, 'tune', 'tune'))).toEqual(d);
    expect(moveTabTo(d, 'tune', 'nope').ok).toBe(false);
  });

  it('restores shipped tabs: one, or all, never the user’s own', () => {
    let d = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'box', grid }));
    d = ok(renameTab(d, 'dashboard', 'Home'));
    d = ok(setTabGrid(d, 'monitor', { ...grid, columns: 6 }, known));
    d = ok(deleteTab(d, 'calibrate'));
    const tune = d.tabs.find((t) => t.id === 'tune');
    const one = ok(restoreShippedTab(d, 'monitor'));
    expect(one.tabs.find((t) => t.id === 'monitor')).toEqual(defaultMonitor());
    expect(one.tabs.find((t) => t.id === 'dashboard')!.name).toBe('Home');
    const all = ok(restoreShipped(d));
    expect(all.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate', 'tune']);
    expect(all.tabs.slice(0, 3)).toEqual(defaultLayout().tabs);
    expect(all.tabs.find((t) => t.id === 'tune')).toEqual(tune);
    expect(restoreShippedTab(d, 'tune').ok).toBe(false);
    // The shipped name taken by a user tab meanwhile: the user's keeps it.
    const taken = ok(renameTab(ok(renameTab(d, 'monitor', 'Scope')), 'tune', 'Monitor'));
    const back = ok(restoreShippedTab(taken, 'monitor'));
    expect(back.tabs.find((t) => t.id === 'tune')!.name).toBe('Monitor');
    expect(back.tabs.find((t) => t.id === 'monitor')!.name).toBe('Monitor (monitor)');
    valid(back);
  });

  it('changes a grid with every panel kept on it, and warns when a panel is smaller than its type wants', () => {
    const d = defaultLayout();
    const n = ok(setTabGrid(d, 'dashboard', { columns: 2, rows: { mode: 'fit', count: 3 }, gap: 4 }, known));
    const t = n.tabs[0];
    for (const p of t.panels) expect(p.x + p.w).toBeLessThanOrEqual(2);
    expect(n.tabs.slice(1)).toEqual(d.tabs.slice(1));
    valid(n);
    const title = (ty: string) => PANELS.find((p) => p.type === ty)!.title;
    const w = gridWarnings(t, known, title);
    // Job is at least 3 of 12 columns (1 of 2) and 4 rows of 88 px: in 3
    // rows of a 720 px window (240 px) that is 2 rows: it fits. Calibration
    // (6 of 12 columns, 5 rows) needs a whole column of 1, and 2 of 1 rows.
    expect(w).toEqual([]);
    const two = ok(setTabGrid(d, 'calibrate', { columns: 2, rows: { mode: 'fixed', px: 500 }, gap: 12 }, known)).tabs[2];
    expect(gridWarnings(two, known, title)).toEqual([]);
    // 8 rows of a 720 px window are 2 rows of 500 px.
    expect(two.panels[0]).toMatchObject({ w: 2, h: 2 });
    // A type wider and taller than these grids hold (a fixture).
    const big = (ty: string) => (ty === 'job' ? { min: { w: 11, h: 9 } } : known(ty));
    const fit3 = ok(setTabGrid(d, 'dashboard', { columns: 3, rows: { mode: 'fit', count: 3 }, gap: 12 }, big)).tabs[0];
    expect(gridWarnings(fit3, big, title)).toEqual(['Job needs the whole row at 3 columns.', 'Job needs 4 rows; with 3 the tab scrolls.']);
    expect(fit3.panels.find((p) => p.id === 'job')).toMatchObject({ x: 0, w: 3, h: 4 });
    // On a 12-column grid it is not the whole row; on one column nothing is said.
    expect(gridWarnings(ok(setTabGrid(d, 'dashboard', { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, big)).tabs[0], big, title)).toEqual([]);
    expect(gridWarnings(ok(setTabGrid(d, 'dashboard', { columns: 1, rows: { mode: 'fixed', px: 88 }, gap: 12 }, big)).tabs[0], big, title)).toEqual([]);
    expect(gridWarnings(d.tabs[0], known, title)).toEqual([]);
  });
});

describe('panels between tabs', () => {
  it('duplicates a panel below the others and copies one to another tab, fitted to its columns', () => {
    let d = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'box', grid: GRID_PRESETS[2].grid }));
    const dash = d.tabs[0];
    const r = duplicatePanel(d, 'dashboard', 'temperatures', known);
    expect(r.ok && r.id).toBe('temperatures-1');
    const d1 = ok(r);
    const copyP = d1.tabs[0].panels.at(-1)!;
    expect(copyP).toMatchObject({ id: 'temperatures-1', type: 'temperatures', x: 0, y: 13, w: 5, h: 5, view: 'basic' });
    expect(d1.tabs[0].panels.slice(0, -1)).toEqual(dash.panels);
    // To a 2-column tab of 500 px rows: its size scaled (5 of 12 columns
    // is 1 of 2; 488 px is one 500 px row), the view and options kept.
    d = ok(copyPanelTo(d, 'dashboard', 'temperatures', 'tune', known));
    expect(d.tabs.find((t) => t.id === 'tune')!.panels).toEqual([{ id: 'temperatures-1', type: 'temperatures', x: 0, y: 0, w: 1, h: 1, view: 'basic', options: {} }]);
    expect(d.tabs[0]).toEqual(dash);
    valid(d);
    expect(copyPanelTo(d, 'dashboard', 'nope', 'tune', known).ok).toBe(false);
    expect(copyPanelTo(d, 'dashboard', 'job', 'nope', known).ok).toBe(false);
    // The cap.
    let full = d;
    while (full.tabs.find((t) => t.id === 'tune')!.panels.length < PANELS_MAX) full = ok(copyPanelTo(full, 'dashboard', 'job', 'tune', known));
    expect(copyPanelTo(full, 'dashboard', 'job', 'tune', known)).toEqual({ ok: false, why: 'Tune has 64 panels, the most a tab may hold.' });
  });

  it('does not copy the advanced view’s restore record', () => {
    const d = defaultLayout();
    const t = { ...d.tabs[0], panels: d.tabs[0].panels.map((p) => (p.id === 'job' ? { ...p, view: 'advanced' as const, restore: { x: 0, w: 4, h: 5, gx: 0, moved: {} } } : p)) };
    const r = ok(duplicatePanel({ ...d, tabs: [t, ...d.tabs.slice(1)] }, 'dashboard', 'job', known));
    expect(r.tabs[0].panels.at(-1)).not.toHaveProperty('restore');
    expect(r.tabs[0].panels.at(-1)!.view).toBe('advanced');
  });
});

describe('import plan', () => {
  const read = (text: string) => {
    const p = parseLayout(text, known);
    if (p.kind !== 'ok') throw new Error(p.kind);
    return p;
  };

  it('a one-tab file adds that tab and touches none of the others', () => {
    const mine = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'box', grid }));
    const other = ok(addTab(defaultLayout(), { name: 'Garage', icon: 'wrench', grid: GRID_PRESETS[1].grid }));
    const file = read(layoutText(oneTabDoc(other, 'garage')!));
    const plan = planImport(mine, { doc: file.doc, filled: file.filled ?? [], problems: [] }, known);
    expect(plan.added).toEqual([{ id: 'garage', name: 'Garage', hidden: false, panels: 0 }]);
    expect(plan.replaced).toEqual([]);
    expect(plan.doc.tabs.slice(0, 4)).toEqual(mine.tabs);
    expect(plan.doc.tabs[4]).toEqual(other.tabs[3]);
    valid(plan.doc);
  });

  it('says what it replaces and what is the same, by name', () => {
    const mine = ok(renameTab(defaultLayout(), 'dashboard', 'Home'));
    const theirs = ok(setTabGrid(defaultLayout(), 'monitor', { ...grid, columns: 6 }, known));
    const file = read(layoutText(theirs));
    const plan = planImport(mine, { doc: file.doc, filled: file.filled ?? [], problems: [] }, known);
    expect(plan.replaced.map((t) => [t.was, t.name])).toEqual([
      ['Home', 'Dashboard'],
      ['Monitor', 'Monitor'],
    ]);
    expect(plan.same).toEqual([{ id: 'calibrate', name: 'Calibrate' }]);
    expect(plan.doc.tabs[1]).toEqual(theirs.tabs[1]);
  });

  it('renames an added tab whose name is taken, and leaves out what the cap does not hold', () => {
    const mine = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'box', grid }));
    const theirs = ok(addTab(defaultLayout(), { name: 'tune ', icon: 'gauge', grid }));
    const t2 = { ...theirs, tabs: theirs.tabs.map((t) => (t.id === 'tune' ? { ...t, id: 'tune-x' } : t)) };
    const file = read(layoutText(oneTabDoc(t2, 'tune-x')!));
    const plan = planImport(mine, { doc: file.doc, filled: file.filled ?? [], problems: [] }, known);
    expect(plan.added).toEqual([{ id: 'tune-x', name: 'tune (tune-x)', hidden: false, panels: 0 }]);
    expect(plan.doc.tabs.find((t) => t.id === 'tune')).toEqual(mine.tabs[3]);
    valid(plan.doc);
    let full = defaultLayout();
    for (let i = 0; full.tabs.length < TABS_MAX; i++) full = ok(addTab(full, { name: `T${i}`, icon: 'box', grid }));
    const p2 = planImport(full, { doc: file.doc, filled: file.filled ?? [], problems: [] }, known);
    expect(p2.leftOut).toEqual([{ id: 'tune-x', name: 'tune', why: 'this layout has 16 tabs, the most it may hold' }]);
    expect(p2.doc).toEqual(full);
  });
});

// A seeded random sequence of operations (mulberry32).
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

type Step = { name: string; may: (before: LayoutDoc) => Set<string>; run: (d: LayoutDoc) => Done };

/** Tab `id`'s panels changed by `f` (null: nothing to do). */
function onTab(x: LayoutDoc, id: string, f: (t: TabLayout) => TabLayout['panels'] | null): Done {
  const tab = x.tabs.find((y) => y.id === id);
  const panels = tab ? f(tab) : null;
  if (!panels) return { ok: false, why: 'nothing' };
  return { ok: true, doc: { ...x, tabs: x.tabs.map((y) => (y.id === id ? { ...y, panels } : y)) } };
}

function steps(r: () => number, d: LayoutDoc): Step[] {
  const pick = <T>(xs: readonly T[]): T => xs[Math.floor(r() * xs.length)];
  const t: TabLayout = pick(d.tabs);
  const u: TabLayout = pick(d.tabs);
  const names = ['Tune', 'tune', 'Monitor', 'A'.repeat(40), 'Shop\tfloor', ' Bed ', 'Ölwechsel', '', 'Garage'];
  const g = pick(GRID_PRESETS).grid;
  const none = () => new Set<string>();
  const only = (...ids: string[]) => () => new Set(ids);
  return [
    { name: 'add', may: none, run: (x) => addTab(x, { name: pick(names) + (r() < 0.5 ? '' : String(Math.floor(r() * 9))), icon: pick(TAB_ICONS), grid: g }) },
    { name: 'rename', may: only(t.id), run: (x) => renameTab(x, t.id, pick(names)) },
    { name: 'icon', may: only(t.id), run: (x) => setTabIcon(x, t.id, pick([...TAB_ICONS, 'bogus'])) },
    { name: 'grid', may: only(t.id), run: (x) => setTabGrid(x, t.id, { columns: 1 + Math.floor(r() * 30), rows: r() < 0.5 ? { mode: 'fit', count: Math.floor(r() * 60) } : { mode: 'fixed', px: Math.floor(r() * 900) }, gap: Math.floor(r() * 60) - 5 }, known) },
    { name: 'duplicate', may: none, run: (x) => duplicateTab(x, t.id) },
    { name: 'delete', may: only(t.id), run: (x) => deleteTab(x, t.id) },
    { name: 'show', may: only(t.id), run: (x) => showTab(x, t.id) },
    { name: 'move', may: none, run: (x) => moveTab(x, t.id, r() < 0.5 ? -1 : 1) },
    { name: 'moveTo', may: none, run: (x) => moveTabTo(x, t.id, r() < 0.2 ? null : u.id) },
    { name: 'restore', may: only(t.id), run: (x) => restoreShippedTab(x, t.id) },
    { name: 'restoreAll', may: only('dashboard', 'monitor', 'calibrate'), run: (x) => restoreShipped(x) },
    {
      name: 'copyPanel',
      may: only(u.id),
      run: (x) => {
        const ps = x.tabs.find((y) => y.id === t.id)?.panels ?? [];
        const p = ps.length ? pick(ps) : null;
        return p ? copyPanelTo(x, t.id, p.id, u.id, known) : { ok: false, why: 'no panel' };
      },
    },
    // Panel-level steps (review finding 4), on the tab as it is after any
    // grid change before: each as the edit session does it.
    {
      name: 'duplicatePanel',
      may: only(t.id),
      run: (x) => {
        const ps = x.tabs.find((y) => y.id === t.id)?.panels ?? [];
        return ps.length ? duplicatePanel(x, t.id, pick(ps).id, known) : { ok: false, why: 'no panel' };
      },
    },
    {
      name: 'addPanel',
      may: only(t.id),
      run: (x) => onTab(x, t.id, (tab) => {
        if (tab.panels.length >= PANELS_MAX) return null;
        const def = pick(PANELS);
        const at = r() < 0.3 ? { x: Math.floor(r() * tab.grid.columns), y: Math.floor(r() * 20) } : undefined;
        return placeNew(tab, { id: `${def.type}-n${Math.floor(r() * 1e6)}`, type: def.type, ...cellsFor(r() < 0.5 ? def.sizes.basic : def.sizes.min, tab.grid), view: 'basic', options: {} }, known, at)?.panels ?? null;
      }),
    },
    { name: 'removePanel', may: only(t.id), run: (x) => onTab(x, t.id, (tab) => (tab.panels.length ? tab.panels.filter((p) => p !== pick(tab.panels)) : null)) },
    {
      name: 'moveResizePanel',
      may: only(t.id),
      run: (x) => onTab(x, t.id, (tab) => {
        if (!tab.panels.length) return null;
        // A place the grid could give: free of the others, any size.
        const p = pick(tab.panels);
        const others = tab.panels.filter((q) => q !== p);
        const w = Math.max(1, Math.min(tab.grid.columns, p.w + pick([-2, -1, 0, 1, 3])));
        const h = Math.max(1, p.h + pick([-2, -1, 0, 2, 9]));
        const pl = r() < 0.7 ? placeFree(others, { w, h }, tab.grid.columns) : { x: Math.floor(r() * tab.grid.columns), y: Math.floor(r() * 30), w, h };
        // As `LayoutStore.place`: fitted, then settled.
        return settle(tab.panels.map((q) => (q === p ? (validPanel({ ...q, ...pl }, tab.grid, known) ?? q) : q)));
      }),
    },
    {
      name: 'view',
      may: only(t.id),
      run: (x) => {
        const tab = x.tabs.find((y) => y.id === t.id)!;
        if (!tab.panels.length) return { ok: false, why: 'no panel' };
        const p = pick(tab.panels);
        const v = withView(tab, p.id, p.view === 'basic' ? 'advanced' : 'basic', known);
        return { ok: true, doc: { ...x, tabs: x.tabs.map((y) => (y.id === t.id ? v : y)) } };
      },
    },
    {
      name: 'import',
      may: only(t.id, `${t.id}-x`),
      run: (x) => {
        const src = x.tabs.find((y) => y.id === t.id)!;
        const file = { v: 3, tabs: [{ ...src, panels: src.panels.slice(1) }, { ...src, id: `${t.id}-x`.slice(0, 32) }] };
        const p = parseLayout(JSON.stringify(file), known);
        if (p.kind !== 'ok') return { ok: false, why: p.kind };
        return { ok: true, doc: planImport(x, { doc: p.doc, filled: p.filled ?? [], problems: p.problems }, known).doc };
      },
    },
  ];
}

describe('any sequence of operations', () => {
  it('keeps the document valid, the caps, unique ids, and every tab it did not name as it was', () => {
    for (let seed = 1; seed <= 120; seed++) {
      const r = rng(seed);
      let d = defaultLayout();
      const applied: string[] = [];
      for (let k = 0; k < 60; k++) {
        const all = steps(r, d);
        const s = all[Math.floor(r() * all.length)];
        const res = s.run(d);
        if (!res.ok) continue;
        const may = s.may(d);
        const before = byId(d);
        const after = byId(res.doc);
        for (const [id, text] of before) if (!may.has(id) && after.has(id)) expect(after.get(id), `seed ${seed} step ${k} ${s.name} changed ${id}`).toBe(text);
        // Only a delete of a user tab removes one.
        for (const id of before.keys()) if (!after.has(id)) expect([s.name, may.has(id)], `seed ${seed} ${s.name} removed ${id}`).toEqual(['delete', true]);
        try {
          valid(res.doc);
        } catch (e) {
          throw new Error(`seed ${seed} step ${k} ${s.name} after ${applied.join(',')}: ${String(e)}`, { cause: e });
        }
        applied.push(s.name);
        d = res.doc;
      }
      expect(applied.length).toBeGreaterThan(10);
    }
  });
});

function mem(init: Record<string, string> = {}): Storage & { data: Record<string, string> } {
  const data = { ...init };
  return { data, getItem: (k) => data[k] ?? null, setItem: (k, v) => void (data[k] = v) };
}

describe('the edit session', () => {
  it('undoes and redoes every step exactly, and Cancel restores the stored layout', () => {
    const s = mem();
    const l = new LayoutStore(known, s, null);
    l.edit('dashboard');
    const start = JSON.stringify(l.draftDoc);
    const r = rng(7);
    const seen: string[] = [start];
    for (let k = 0; k < 40; k++) {
      const all = steps(r, l.draftDoc!);
      const st = all[Math.floor(r() * all.length)];
      const before = JSON.stringify(l.draftDoc);
      const why = l.apply(st.run);
      const now = JSON.stringify(l.draftDoc);
      if (why !== null || now === before) {
        expect(l.draftDoc && JSON.stringify(l.draftDoc)).toBe(before);
        continue;
      }
      seen.push(now);
    }
    expect(seen.length).toBeGreaterThan(5);
    expect(l.dirty).toBe(true);
    // Back through every state, then forward again.
    for (let i = seen.length - 2; i >= 0; i--) {
      expect(l.undo()).toBe(true);
      expect(JSON.stringify(l.draftDoc)).toBe(seen[i]);
    }
    expect(l.undo()).toBe(false);
    expect(l.canUndo).toBe(false);
    expect(l.dirty).toBe(false);
    for (let i = 1; i < seen.length; i++) {
      expect(l.redo()).toBe(true);
      expect(JSON.stringify(l.draftDoc)).toBe(seen[i]);
    }
    expect(l.redo()).toBe(false);
    // A new step drops the redo stack.
    l.undo();
    l.apply((d) => renameTab(d, 'dashboard', 'Fresh name'));
    expect(l.canRedo).toBe(false);
    l.cancel();
    expect(l.editing).toBe(false);
    expect(l.doc).toEqual(defaultLayout());
    expect(s.data[LAYOUT_KEY]).toBeUndefined();
  });

  it('keeps at most UNDO_MAX steps; a refused or empty step is not one', () => {
    const l = new LayoutStore(known, mem(), null);
    l.edit('dashboard');
    expect(l.apply((d) => renameTab(d, 'dashboard', 'Monitor'))).toBe('Another tab is called “Monitor”.');
    expect(l.apply((d) => ({ ok: true, doc: d }))).toBeNull();
    expect(l.canUndo).toBe(false);
    for (let i = 0; i < UNDO_MAX + 5; i++) l.apply((d) => renameTab(d, 'dashboard', `N${i}`));
    let n = 0;
    while (l.undo()) n++;
    expect(n).toBe(UNDO_MAX);
    expect(l.draftDoc!.tabs[0].name).toBe('N4');
  });

  it('spans tabs: a new tab, panels on it, Save stores every tab of the session', () => {
    const s = mem();
    const l = new LayoutStore(known, s, null);
    l.edit('dashboard');
    let id: string | undefined;
    l.apply((d) => {
      const r = addTab(d, { name: 'Tune', icon: 'sliders-horizontal', grid: GRID_PRESETS[2].grid });
      id = r.ok ? r.id : undefined;
      return r;
    });
    expect(id).toBe('tune');
    l.edit('tune');
    expect(l.draft!.id).toBe('tune');
    l.add('bedmesh', { w: 4, h: 3 });
    l.add('shaper', { w: 6, h: 6 });
    l.edit('dashboard');
    l.remove('macros');
    expect(l.save()).toEqual({ ok: true });
    const stored = JSON.parse(s.data[LAYOUT_KEY]) as LayoutDoc;
    expect(stored.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate', 'tune']);
    // Sizes scaled to the tab's grid: 4 of 12 columns is 1 of 2; 3 or 6
    // rows of 88 px fit in one or two rows of 500 px; the second goes in
    // the first free place, beside the first (the mockup's Tune tab).
    expect(stored.tabs[3].panels.map((p) => [p.type, p.x, p.y, p.w, p.h])).toEqual([
      ['bedmesh', 0, 0, 1, 1],
      ['shaper', 1, 0, 1, 2],
    ]);
    expect(stored.tabs[0].panels.map((p) => p.id)).not.toContain('macros');
    // Read back by another page: the same.
    expect(new LayoutStore(known, s, null).doc).toEqual(stored);
  });

  it('a panel moved by the grid with nothing changed is no undo step', () => {
    const l = new LayoutStore(known, mem(), null);
    l.edit('dashboard');
    const j = l.draft!.panels[0];
    l.place([{ id: j.id, x: j.x, y: j.y, w: j.w, h: j.h }]);
    expect(l.canUndo).toBe(false);
    l.place([{ id: j.id, x: j.x, y: j.y + 20, w: j.w, h: j.h }]);
    expect(l.canUndo).toBe(true);
  });

  it('imports through a preview into the session; Undo takes it back', () => {
    const l = new LayoutStore(known, mem(), null);
    const other = ok(addTab(defaultLayout(), { name: 'Garage', icon: 'wrench', grid }));
    const pr = l.previewImport(layoutText(oneTabDoc(other, 'garage')!));
    if (!('plan' in pr)) throw new Error(pr.why);
    // Nothing applied by the preview.
    expect(l.editing).toBe(false);
    expect(l.doc).toEqual(defaultLayout());
    expect(pr.plan.added).toEqual([{ id: 'garage', name: 'Garage', hidden: false, panels: 0 }]);
    expect(pr.plan.problems).toEqual([]);
    l.applyImport(pr.plan);
    expect(l.editing).toBe(true);
    expect(l.draftDoc!.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate', 'garage']);
    l.undo();
    expect(l.draftDoc).toEqual(defaultLayout());
    expect(l.previewImport('{"v":1')).toMatchObject({ why: expect.stringMatching(/^Not a layout: not JSON/) });
    expect(l.previewImport(JSON.stringify({ v: 99, tabs: [] }))).toEqual({ why: 'The file is layout version 99; this page reads version 3.' });
  });

  it('exports one tab or the whole layout (the draft while editing)', () => {
    const l = new LayoutStore(known, mem(), null);
    expect(JSON.parse(l.exportText('monitor'))).toEqual({ v: 3, tabs: [defaultMonitor()] });
    l.edit('dashboard');
    l.apply((d) => renameTab(d, 'dashboard', 'Home'));
    expect(JSON.parse(l.exportText()).tabs[0].name).toBe('Home');
    expect(JSON.parse(l.exportText('dashboard')).tabs).toHaveLength(1);
  });
});

// The stage 4 review's findings, each reproduced as it was found.
describe('review findings (stage 4)', () => {
  const garageFile = () => layoutText(oneTabDoc(ok(addTab(defaultLayout(), { name: 'Garage', icon: 'wrench', grid })), 'garage')!);

  it('1: Apply merges the file into the draft as it is then, keeping an edit made after the preview', () => {
    const l = new LayoutStore(known, mem(), null);
    const pr = l.previewImport(garageFile());
    if (!('plan' in pr)) throw new Error(pr.why);
    l.edit('dashboard');
    l.apply((d) => addTab(d, { name: 'Mine', icon: 'box', grid }));
    expect(l.applyImport(pr.plan).ok).toBe(true);
    expect(l.draftDoc!.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate', 'mine', 'garage']);
  });

  it('1: Apply that would now do something else than the preview said applies nothing and gives the new plan', () => {
    const l = new LayoutStore(known, mem(), null);
    const pr = l.previewImport(garageFile());
    if (!('plan' in pr)) throw new Error(pr.why);
    l.edit('dashboard');
    // A tab with the file's id, made after the preview: the file now replaces it.
    l.apply((d) => addTab(d, { name: 'Garage', icon: 'box', grid: GRID_PRESETS[2].grid }));
    const before = layoutText(l.draftDoc!);
    const r = l.applyImport(pr.plan);
    expect(r.ok).toBe(false);
    expect(!r.ok && r.why).toMatch(/changed since this preview/);
    expect(r.plan.added).toEqual([]);
    expect(r.plan.replaced.map((t) => t.id)).toEqual(['garage']);
    expect(layoutText(l.draftDoc!)).toBe(before);
    // Asked again with the new plan: applied.
    expect(l.applyImport(r.plan).ok).toBe(true);
  });

  it('1: a layout another browser tab saved after the preview is kept by Apply and Save', () => {
    const s = mem();
    const l = new LayoutStore(known, s, null);
    const pr = l.previewImport(garageFile());
    if (!('plan' in pr)) throw new Error(pr.why);
    const o2 = new LayoutStore(known, s, null);
    o2.edit('dashboard');
    o2.apply((d) => addTab(d, { name: 'Shop', icon: 'box', grid }));
    expect(o2.save().ok).toBe(true);
    l.changedElsewhere();
    expect(l.applyImport(pr.plan).ok).toBe(true);
    expect(l.save().ok).toBe(true);
    expect((JSON.parse(s.data[LAYOUT_KEY]) as LayoutDoc).tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate', 'shop', 'garage']);
  });

  it('1 (M20): a layout saved elsewhere during a session is flagged; Save refuses unasked; Cancel shows it', () => {
    const s = mem();
    const l = new LayoutStore(known, s, null);
    l.edit('dashboard');
    l.apply((d) => renameTab(d, 'dashboard', 'Mine'));
    const o2 = new LayoutStore(known, s, null);
    o2.edit('dashboard');
    o2.apply((d) => addTab(d, { name: 'Shop', icon: 'box', grid }));
    expect(o2.save().ok).toBe(true);
    l.changedElsewhere();
    expect(l.elsewhere).toBe(true);
    expect(l.save()).toMatchObject({ ok: false, why: 'changed' });
    expect(l.editing).toBe(true);
    l.cancel();
    expect(l.doc.tabs.map((t) => t.id)).toContain('shop');
    expect(l.doc.tabs[0].name).toBe('Dashboard');
  });

  it('4: a panel copied into a hole of another grid never lands on a panel', () => {
    let d = ok(addTab(defaultLayout(), { name: 'Tune', icon: 'gauge', grid: GRID_PRESETS[2].grid }));
    d = { ...d, tabs: d.tabs.map((t) => (t.id === 'tune' ? { ...t, panels: [{ id: 'shaper', type: 'shaper', x: 0, y: 0, w: 1, h: 2, view: 'basic' as const, options: {} }] } : t.id === 'dashboard' ? { ...t, panels: t.panels.filter((p) => p.id !== 'macros') } : t)) };
    const r = ok(copyPanelTo(d, 'tune', 'shaper', 'dashboard', known));
    valid(r);
    // The panels that were there stay where they were.
    expect(r.tabs[0].panels.slice(0, -1)).toEqual(d.tabs[0].panels);
  });

  it('4: a new panel is fitted before it is placed: a hole narrower than its minimum is passed over, no panel is pushed', () => {
    const min = cellsFor(known('job')!.min, grid);
    const a = { id: 'a', type: 'job', x: 0, y: 0, w: 5, h: min.h, view: 'basic' as const, options: {} };
    const b = { id: 'b', type: 'job', x: 5 + min.w - 1, y: 0, w: 12 - (5 + min.w - 1), h: min.h, view: 'basic' as const, options: {} };
    const tab = { ...defaultLayout().tabs[0], panels: [a, b] };
    const put = placeNew(tab, { id: 'n', type: 'job', w: 1, h: 1 }, known)!;
    expect(put.panels.slice(0, 2)).toEqual([a, b]);
    expect(put.placed).toMatchObject({ x: 0, y: min.h, w: min.w });
  });

  it('5: the preview says what a replaced tab becomes (hidden, panels) and the shown count; no tab shown is refused', () => {
    const l = new LayoutStore(known, mem(), null);
    const file = JSON.stringify({ v: 3, tabs: [{ id: 'dashboard', name: 'Spare ideas', icon: 'star', grid, panels: [], hidden: true }] });
    const pr = l.previewImport(file);
    if (!('plan' in pr)) throw new Error(pr.why);
    expect(pr.plan.replaced).toEqual([{ id: 'dashboard', name: 'Spare ideas', hidden: true, panels: 0, was: 'Dashboard', wasHidden: false, wasPanels: 9 }]);
    expect(pr.plan.shown).toEqual({ before: 3, after: 2 });
    expect(pr.plan.refused).toBeNull();
    // Only the Dashboard shown here: the same file would hide every tab.
    l.edit('dashboard');
    l.apply((d) => deleteTab(d, 'monitor'));
    l.apply((d) => deleteTab(d, 'calibrate'));
    const before = layoutText(l.draftDoc!);
    const p2 = l.previewImport(file);
    if (!('plan' in p2)) throw new Error(p2.why);
    expect(p2.plan.refused).toMatch(/no tab shown/);
    expect(p2.plan.shown).toEqual({ before: 1, after: 0 });
    const r = l.applyImport(p2.plan);
    expect(r.ok).toBe(false);
    expect(layoutText(l.draftDoc!)).toBe(before);
  });

  it('6: a file nested too deep is refused without throwing; so is a stored text, which is kept', () => {
    const nest = (n: number) => '['.repeat(n) + ']'.repeat(n);
    const text = (n: number) => `{"v":3,"tabs":[{"id":"x","name":"X","icon":"box","grid":{"columns":12,"rows":{"mode":"fixed","px":88},"gap":12},"panels":[{"id":"a","type":"job","x":0,"y":0,"w":4,"h":5,"options":{"z":${nest(n)}}}]}]}`;
    const l = new LayoutStore(known, mem(), null);
    for (const n of [65, 10_000, 100_000]) expect(l.previewImport(text(n))).toEqual({ why: 'Not a layout: nested deeper than 64 levels.' });
    // 64 levels in all is fine: the document itself takes 6.
    expect('plan' in l.previewImport(text(58))).toBe(true);
    // A string holding brackets is not nesting.
    expect('plan' in l.previewImport(text(1).replace('"z":[]', `"z":"${'['.repeat(500)}"`))).toBe(true);
    const s = mem({ [LAYOUT_KEY]: text(100_000) });
    const l2 = new LayoutStore(known, s, null);
    expect(l2.notice).toMatch(/cannot be read \(nested deeper than 64 levels\)/);
    expect(() => l2.edit('dashboard')).not.toThrow();
    expect(s.data[LAYOUT_KEY]).toBe(text(100_000));
  });

  it('7: a row change that would push panels below the last row packs them up, says so, and reads back unchanged', () => {
    const r = addTab(defaultLayout(), { name: 'Tall', icon: 'box', grid: { columns: 1, rows: { mode: 'fixed', px: 800 }, gap: 0 } });
    const d: LayoutDoc = { ...ok(r), tabs: ok(r).tabs.map((t) => (t.id === 'tall' ? { ...t, panels: [0, 8, 700].map((y, i) => ({ id: `job-${i}`, type: 'job', x: 0, y, w: 1, h: 8, view: 'basic' as const, options: {} })) } : t)) };
    valid(d);
    const l = new LayoutStore(known, mem({ [LAYOUT_KEY]: layoutText(d) }), null);
    expect(l.notice).toBeNull();
    l.edit('tall');
    const note = l.setGrid({ columns: 1, rows: { mode: 'fixed', px: 40 }, gap: 0 });
    expect(note).toMatch(/moved up/);
    valid(l.draftDoc!);
    // 20 times the rows: the last would start on row 14000; packed under the others.
    expect(l.draft!.panels.map((p) => [p.y, p.h])).toEqual([[0, 160], [160, 160], [320, 160]]);
    // Without packing nothing is said.
    l.undo();
    expect(l.setGrid({ columns: 1, rows: { mode: 'fixed', px: 400 }, gap: 0 })).toBeNull();
    valid(l.draftDoc!);
  });
});
