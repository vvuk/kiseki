// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The layout document: validation, the default, unknown types and newer
// versions kept, migration, the stored text, fit-mode rows, the registry,
// edit mode's save, cancel and reset.
import { describe, expect, it } from 'vitest';
import { availHeight, rowHeight } from './fit';
import { defaultCalibrate, defaultDashboard, defaultLayout, defaultMonitor, LAYOUT_VERSION, TABS_MAX, stage3, layoutText, migrate, parseLayout, readingOrder, validGrid, withView, type Known, type LayoutDoc, type PanelPlace, type TabLayout } from './layout';
import { known, panelDef, PANELS } from './registry';
import { BEFORE_REPAIR_KEY, IMPORT_MAX_CHARS, LAYOUT_KEY, LayoutStore, UNREADABLE_KEY, type Storage } from './store.svelte';

const K: Known = (t) => (t === 'job' ? { min: { w: 3, h: 3 } } : t === 'events' ? { min: { w: 3, h: 2 } } : null);

function mem(init: Record<string, string> = {}): Storage & { data: Record<string, string> } {
  const data = { ...init };
  return { data, getItem: (k) => data[k] ?? null, setItem: (k, v) => void (data[k] = v) };
}

const doc = (panels: unknown[], grid: unknown = { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, more: Record<string, unknown> = {}) =>
  JSON.stringify({ v: LAYOUT_VERSION, tabs: [{ id: 'dashboard', name: 'Dashboard', icon: 'layout-grid', grid, panels }], ...more });

describe('layout document', () => {
  it('ships the Dashboard: 12 columns, 88 px fixed rows, the mockup\'s arrangement in basic views', () => {
    const d = defaultDashboard();
    expect(d.grid).toEqual({ columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 });
    // Job, Temperatures, Live tune; Toolhead, Objects, Console; Files,
    // Macros, Machine.
    expect(readingOrder(d.panels).map((p) => p.type)).toEqual(['job', 'temperatures', 'livetune', 'toolhead', 'objects', 'console', 'files', 'macros', 'machine']);
    expect(d.panels.every((p) => p.view === 'basic')).toBe(true);
    // Every shipped panel is a known type at least its minimum size and
    // inside the grid.
    for (const p of d.panels) {
      const def = panelDef(p.type)!;
      expect(def).not.toBeNull();
      expect(p.w).toBeGreaterThanOrEqual(def.sizes.min.w);
      expect(p.h).toBeGreaterThanOrEqual(def.sizes.min.h);
      expect(p.x + p.w).toBeLessThanOrEqual(12);
    }
    // No two shipped panels overlap.
    for (const a of d.panels)
      for (const b of d.panels)
        if (a !== b) expect(a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h).toBe(false);
    expect(defaultLayout().v).toBe(LAYOUT_VERSION);
  });

  it('round-trips its own text', () => {
    const p = parseLayout(layoutText(defaultLayout()), known);
    expect(p).toEqual({ kind: 'ok', doc: defaultLayout(), problems: [], filled: [] });
  });

  it('clamps the grid settings into their ranges', () => {
    const problems: string[] = [];
    expect(validGrid({ columns: 40, rows: { mode: 'fixed', px: 10 }, gap: -3 }, problems)).toEqual({ columns: 24, rows: { mode: 'fixed', px: 40 }, gap: 0 });
    expect(problems).toEqual(['grid: columns 40 -> 24']);
    expect(validGrid({ columns: 0, rows: { mode: 'fixed', px: 9000 }, gap: 12 })).toEqual({ columns: 1, rows: { mode: 'fixed', px: 800 }, gap: 12 });
    expect(validGrid({ columns: 5, rows: { mode: 'fit', count: 5 }, gap: 8 })).toEqual({ columns: 5, rows: { mode: 'fit', count: 5 }, gap: 8 });
    expect(validGrid({ columns: 2.6, rows: { mode: 'fit' }, gap: 8 }).columns).toBe(3);
  });

  it('fits a panel into the grid and to its minimum size', () => {
    const p = parseLayout(doc([{ id: 'a', type: 'job', x: 11, y: -1, w: 1, h: 1 }, { id: 'b', type: 'events', x: 0, y: 2, w: 30, h: 2.4 }]), K);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.doc.tabs[0].panels.map(({ x, y, w, h }) => ({ x, y, w, h }))).toEqual([
      { x: 9, y: 0, w: 3, h: 3 },
      // Fitted, it overlapped the first: moved down below it.
      { x: 0, y: 3, w: 12, h: 2 },
    ]);
  });

  it('keeps a panel of an unknown type with every field', () => {
    const odd = { id: 'cam', type: 'camera', x: 2, y: 3, w: 4, h: 3, view: 'basic', options: { url: 'http://cam' }, tint: 'red' };
    const p = parseLayout(doc([odd], undefined, { theme: { accent: 'green' } }), K);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.doc.tabs[0].panels[0]).toEqual(odd);
    // Fields this version does not know stay on their object.
    expect(p.doc.theme).toEqual({ accent: 'green' });
    expect(JSON.parse(layoutText(p.doc)).tabs[0].panels[0]).toEqual(odd);
  });

  it('keeps a newer version as text, not interpreted', () => {
    const text = JSON.stringify({ v: LAYOUT_VERSION + 1, tabs: 'something else' });
    expect(parseLayout(text, K)).toEqual({ kind: 'newer', v: LAYOUT_VERSION + 1, text });
  });

  it('says why a text is not a layout', () => {
    expect(parseLayout('{"v":1,', K)).toMatchObject({ kind: 'bad', why: expect.stringMatching(/^not JSON/) });
    expect(parseLayout('[1]', K)).toMatchObject({ kind: 'bad', why: 'not a JSON object' });
    expect(parseLayout('{"tabs":[]}', K)).toMatchObject({ kind: 'bad', why: 'no version ("v")' });
    expect(parseLayout('{"v":1}', K)).toMatchObject({ kind: 'bad', why: 'no "tabs" list' });
  });

  it('migrates an older version through the hook', () => {
    // A pretend version 2 moves a top-level column count into the tabs.
    const migrations = {
      1: (d: Record<string, unknown>) => ({ ...d, cols: undefined, tabs: (d.tabs as Record<string, unknown>[]).map((t) => ({ ...t, grid: { columns: d.cols } })) }),
    };
    const old = { v: 1, cols: 6, tabs: [{ id: 'dashboard', panels: [] }] };
    expect(migrate(old, migrations, 2)).toEqual({ v: 2, cols: undefined, tabs: [{ id: 'dashboard', panels: [], grid: { columns: 6 } }] });
    // No migration for a version: read as it is.
    expect(migrate(old, {}, 2)).toBe(old);
    // At the current version nothing runs.
    const current = { ...old, v: LAYOUT_VERSION };
    expect(migrate(current, migrations)).toBe(current);
  });

  it('gives each panel its own id and leaves out what has none', () => {
    const p = parseLayout(doc([{ id: 'a', type: 'job' }, { id: 'a', type: 'job' }, { type: 'job' }]), K);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.doc.tabs[0].panels.map((q) => q.id)).toEqual(['a', 'job-1']);
    expect(p.problems).toEqual([
      'tab dashboard: panel 3 has no id or type, left out',
      'tab dashboard: overlapping panels moved down (job-1)',
      'tab monitor: missing, the shipped one added',
      'tab calibrate: missing, the shipped one added',
    ]);
  });

  it('migrates a stage 1 layout: Jog becomes Toolhead, Temperatures and Live tune are added, nothing dropped', () => {
    const v1 = {
      v: 1,
      tabs: [
        {
          id: 'dashboard',
          grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 },
          panels: [
            { id: 'machine', type: 'machine', x: 0, y: 0, w: 5, h: 6, view: 'basic', options: {} },
            { id: 'job', type: 'job', x: 5, y: 0, w: 7, h: 6, view: 'basic', options: {} },
            { id: 'jog', type: 'jog', x: 0, y: 6, w: 5, h: 4, view: 'basic', options: { mine: 1 }, extra: 'kept' },
            { id: 'cam', type: 'camera', x: 5, y: 6, w: 7, h: 4, view: 'basic', options: {} },
          ],
        },
        // A tab with Job and its own Live tune: nothing added for it.
        { id: 'other', grid: { columns: 6, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels: [{ id: 'j', type: 'job', x: 0, y: 0, w: 4, h: 5 }, { id: 't', type: 'livetune', x: 0, y: 5, w: 4, h: 5 }] },
      ],
    };
    const p = parseLayout(JSON.stringify(v1), known);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.doc.v).toBe(3);
    const [dash, other] = p.doc.tabs;
    // Version 3 adds the shipped Monitor and Calibrate after them.
    expect(p.doc.tabs.map((t) => t.id)).toEqual(['dashboard', 'other', 'monitor', 'calibrate']);
    expect(dash.panels.map((q) => [q.id, q.type])).toEqual([
      ['machine', 'machine'],
      ['job', 'job'],
      ['jog', 'toolhead'],
      ['cam', 'camera'],
      ['temperatures-1', 'temperatures'],
      ['livetune-1', 'livetune'],
    ]);
    // The renamed panel keeps its place, options and unknown fields.
    expect(dash.panels[2]).toMatchObject({ x: 0, y: 6, w: 5, h: 4, options: { mine: 1 }, extra: 'kept' });
    // The added ones go below every panel, in their basic view.
    expect(dash.panels[4]).toMatchObject({ x: 0, y: 10, view: 'basic' });
    expect(dash.panels[5].y).toBeGreaterThanOrEqual(10 + dash.panels[4].h);
    expect(other.panels.map((q) => q.type)).toEqual(['job', 'livetune']);
    // A stored stage 1 document is read the same way by the store.
    const l = new LayoutStore(known, mem({ [LAYOUT_KEY]: JSON.stringify(v1) }));
    expect(l.tab('dashboard').panels.map((q) => q.type)).toEqual(['machine', 'job', 'toolhead', 'camera', 'temperatures', 'livetune']);
  });

  it('migrates a version 2 layout: Monitor and Calibrate added, the Dashboard untouched', () => {
    const dash: Record<string, unknown> = {
      id: 'dashboard',
      name: 'Mine',
      icon: 'layout-grid',
      grid: { columns: 8, rows: { mode: 'fit', count: 5 }, gap: 4 },
      panels: [{ id: 'j', type: 'job', x: 1, y: 2, w: 4, h: 5, view: 'advanced', options: { a: 1 }, later: 'kept' }, { id: 'x', type: 'from-the-future', x: 0, y: 9, w: 3, h: 3, view: 'basic', options: {}, z: [1] }],
      own: 'field',
    };
    const v2 = { v: 2, tabs: [dash], top: 'kept' };
    const before = JSON.stringify(v2);
    const m = migrate(v2);
    // The input is not changed; the result is version 3.
    expect(JSON.stringify(v2)).toBe(before);
    expect(m.v).toBe(3);
    expect(m.top).toBe('kept');
    const tabs = m.tabs as TabLayout[];
    expect(tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate']);
    // The user's Dashboard exactly as it was (unknown type and fields included).
    expect(tabs[0]).toEqual(dash);
    expect(tabs[1]).toEqual(defaultMonitor());
    expect(tabs[2]).toEqual(defaultCalibrate());
    // Idempotent: the step again adds nothing.
    expect(stage3(m)).toEqual(m);
    expect(migrate(m)).toEqual(m);
    // Read and validated, the Dashboard keeps its panels and places.
    const p = parseLayout(before, known);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.doc.tabs[0].panels).toEqual(dash.panels);
    expect(p.doc.tabs[0].grid).toEqual(dash.grid);
    expect(p.doc.tabs[0].name).toBe('Mine');
    // A tab the document already has under a shipped id is not replaced.
    const own = { v: 2, tabs: [dash, { id: 'monitor', name: 'Mine too', icon: 'activity', grid: dash.grid, panels: [] }] };
    const o = migrate(own).tabs as TabLayout[];
    expect(o.map((t) => [t.id, t.name])).toEqual([['dashboard', 'Mine'], ['monitor', 'Mine too'], ['calibrate', 'Calibrate']]);
    // A newer version is kept as text, not migrated.
    const newer = JSON.stringify({ v: LAYOUT_VERSION + 1, tabs: [] });
    expect(parseLayout(newer, known)).toEqual({ kind: 'newer', v: LAYOUT_VERSION + 1, text: newer });
    // A document without tabs is left to validation.
    expect(stage3({ v: 2 })).toEqual({ v: 2 });
  });

  it('ships Dashboard, Monitor and Calibrate; Reset gives each tab its own default', () => {
    expect(defaultLayout().tabs.map((t) => [t.id, t.name, t.icon])).toEqual([
      ['dashboard', 'Dashboard', 'layout-grid'],
      ['monitor', 'Monitor', 'activity'],
      ['calibrate', 'Calibrate', 'crosshair'],
    ]);
    // The Monitor: the old page's order, 12 columns, nothing overlapping, every panel a known type at least its minimum.
    const mon = defaultMonitor();
    expect(mon.grid).toEqual({ columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 });
    expect(readingOrder(mon.panels).map((p) => p.type)).toEqual(['monitor-controls', 'monitor-health', 'monitor-queue', 'monitor-trace', 'monitor-segments', 'monitor-motors', 'monitor-motion', 'monitor-thermal', 'monitor-links', 'monitor-events', 'monitor-hostcost']);
    const p = parseLayout(JSON.stringify(defaultLayout()), known);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.problems).toEqual([]);
    expect(p.doc.tabs[1]).toEqual(mon);
    // The Calibrate tab: the calibration page alone, filling the window.
    expect(defaultCalibrate()).toMatchObject({ grid: { columns: 12, rows: { mode: 'fit', count: 8 } }, panels: [{ type: 'calibration', x: 0, y: 0, w: 12, h: 8 }] });
    const l = new LayoutStore(known, mem());
    for (const id of ['monitor', 'calibrate']) {
      l.edit(id);
      l.draft!.panels = l.draft!.panels.slice(1);
      l.reset();
      expect(l.draft).toEqual(id === 'monitor' ? defaultMonitor() : defaultCalibrate());
      l.cancel();
    }
    // Saving one tab leaves the others as they are.
    l.edit('monitor');
    l.remove('hostcost');
    expect(l.save()).toEqual({ ok: true });
    expect(l.tab('monitor').panels.map((q) => q.id)).not.toContain('hostcost');
    expect(l.tab('dashboard')).toEqual(defaultDashboard());
    expect(l.tab('calibrate')).toEqual(defaultCalibrate());
  });

  it('grows a panel switched to advanced and gives its size back in basic', () => {
    const l = new LayoutStore(known, mem());
    l.setPanel('temperatures', { view: 'advanced' });
    const t = () => l.tab('dashboard').panels.find((p) => p.id === 'temperatures')!;
    // Temperatures 5x5 grows to its advanced 5x9; Objects and Console,
    // under it now, move down below it.
    expect(t()).toMatchObject({ view: 'advanced', x: 4, y: 0, w: 5, h: 9, restore: { w: 5, h: 5 } });
    const panels = l.tab('dashboard').panels;
    for (const a of panels)
      for (const b of panels)
        if (a !== b) expect(a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h, `${a.id} ${b.id}`).toBe(false);
    l.setPanel('temperatures', { view: 'basic' });
    expect(t()).toMatchObject({ view: 'basic', w: 5, h: 5 });
    expect(t()).not.toHaveProperty('restore');
    // A panel already as big as its advanced size keeps its size.
    l.edit('dashboard');
    l.place([{ id: 'job', x: 0, y: 0, w: 4, h: 12 }]);
    l.setPanel('job', { view: 'advanced' });
    expect(l.draft!.panels.find((p) => p.id === 'job')).toMatchObject({ view: 'advanced', h: 12 });
    expect(l.draft!.panels.find((p) => p.id === 'job')).not.toHaveProperty('restore');
  });

  it('orders panels for one column: top to bottom, then left to right', () => {
    expect(readingOrder([{ x: 5, y: 0 }, { x: 0, y: 6 }, { x: 0, y: 0 }]).map((p) => `${p.x},${p.y}`)).toEqual(['0,0', '5,0', '0,6']);
  });
});

describe('fit-mode rows', () => {
  it('divides the height under the top bar into the rows', () => {
    expect(rowHeight({ mode: 'fit', count: 5 }, 900)).toEqual({ px: 180, scrolls: false });
    expect(rowHeight({ mode: 'fit', count: 6 }, 1000)).toEqual({ px: 166, scrolls: false });
  });
  it('falls back to 40 px rows and scrolling below that', () => {
    expect(rowHeight({ mode: 'fit', count: 20 }, 700)).toEqual({ px: 40, scrolls: true });
    expect(rowHeight({ mode: 'fit', count: 5 }, 200)).toEqual({ px: 40, scrolls: false });
    expect(rowHeight({ mode: 'fit', count: 5 }, 199)).toEqual({ px: 40, scrolls: true });
  });
  it('uses fixed rows as they are', () => {
    expect(rowHeight({ mode: 'fixed', px: 88 }, 10)).toEqual({ px: 88, scrolls: false });
  });
  it('measures from the grid top to the window bottom', () => {
    expect(availHeight(1000, 120, 16)).toBe(864);
    expect(availHeight(100, 120, 16)).toBe(0);
  });
});

describe('panel registry', () => {
  it('has the panels, each with a size, a group and its wants', () => {
    const monitor = ['monitor-controls', 'monitor-events', 'monitor-health', 'monitor-hostcost', 'monitor-links', 'monitor-loadcell', 'monitor-motion', 'monitor-motors', 'monitor-queue', 'monitor-segments', 'monitor-thermal', 'monitor-trace'];
    expect(PANELS.map((p) => p.type).sort()).toEqual(['bedmesh', 'calibration', 'camera', 'console', 'events', 'fans', 'files', 'job', 'livetune', 'machine', 'macros', ...monitor, 'objects', 'shaper', 'temperatures', 'toolhead']);
    for (const p of PANELS) {
      expect(p.sizes.min.w).toBeLessThanOrEqual(p.sizes.basic.w);
      expect(p.sizes.min.h).toBeLessThanOrEqual(p.sizes.basic.h);
      expect(p.sizes.basic.w).toBeLessThanOrEqual(12);
      expect(p.sizes.basic.w).toBeLessThanOrEqual(p.sizes.advanced.w);
      expect(p.sizes.basic.h).toBeLessThanOrEqual(p.sizes.advanced.h);
      expect(p.sizes.advanced.w).toBeLessThanOrEqual(12);
      expect(['printing', 'machine', 'diagnostics', 'calibration']).toContain(p.group);
    }
    // Stage 2: every redesigned panel has both views but Fans and outputs.
    expect(PANELS.filter((p) => p.hasAdvanced).map((p) => p.type).sort()).toEqual(['bedmesh', 'console', 'files', 'job', 'livetune', 'machine', 'macros', 'monitor-controls', 'monitor-links', 'objects', 'shaper', 'temperatures', 'toolhead']);
    // Stage 3: the monitor's and the calibration page's code is loaded on demand.
    for (const t of [...monitor, 'calibration']) {
      expect(panelDef(t)?.component, t).toBeUndefined();
      expect(typeof panelDef(t)?.load, t).toBe('function');
    }
    expect(known('calibration')).toEqual({ min: { w: 6, h: 5 }, advanced: undefined });
    expect(panelDef('nope')).toBeNull();
    expect(known('job')).toEqual({ min: { w: 3, h: 4 }, advanced: { w: 4, h: 8 } });
    expect(known('machine')).toEqual({ min: { w: 3, h: 4 }, advanced: { w: 6, h: 8 } });
    expect(known('fans')).toEqual({ min: { w: 3, h: 3 }, advanced: undefined });
    expect(known('nope')).toBeNull();
  });
});

describe('layout store and edit mode', () => {
  const stored = (s: Storage & { data: Record<string, string> }) => JSON.parse(s.data[LAYOUT_KEY]) as LayoutDoc;

  it('shows the default with nothing stored and writes only on Save', () => {
    const s = mem();
    const l = new LayoutStore(known, s);
    expect(l.tab('dashboard')).toEqual(defaultDashboard());
    l.edit('dashboard');
    expect(l.editing).toBe(true);
    l.place([{ id: 'job', x: 0, y: 30, w: 6, h: 4 }]);
    expect(s.data[LAYOUT_KEY]).toBeUndefined();
    l.save();
    expect(l.editing).toBe(false);
    expect(stored(s).tabs[0].panels.find((p) => p.id === 'job')).toMatchObject({ x: 0, y: 30, w: 6, h: 4 });
    // A new store (a reload) reads it back.
    expect(new LayoutStore(known, s).tab('dashboard').panels.find((p) => p.id === 'job')).toMatchObject({ y: 30, w: 6 });
  });

  it('discards the draft on Cancel', () => {
    const s = mem();
    const l = new LayoutStore(known, s);
    l.edit('dashboard');
    l.remove('events');
    l.setGrid({ columns: 6, rows: { mode: 'fit', count: 4 }, gap: 4 });
    expect(l.draft?.panels.some((p) => p.id === 'events')).toBe(false);
    l.cancel();
    expect(l.editing).toBe(false);
    expect(l.tab('dashboard')).toEqual(defaultDashboard());
    expect(s.data[LAYOUT_KEY]).toBeUndefined();
  });

  it('resets the draft to the shipped layout, kept only by Save', () => {
    const s = mem({ [LAYOUT_KEY]: doc([{ id: 'j', type: 'job', x: 0, y: 0, w: 4, h: 4 }], { columns: 6, rows: { mode: 'fixed', px: 100 }, gap: 8 }) });
    const l = new LayoutStore(known, s);
    expect(l.tab('dashboard').grid.columns).toBe(6);
    l.edit('dashboard');
    l.reset();
    expect(l.draft).toEqual(defaultDashboard());
    l.cancel();
    expect(l.tab('dashboard').grid.columns).toBe(6);
    l.edit('dashboard');
    l.reset();
    l.save();
    expect(stored(s).tabs[0]).toEqual(defaultDashboard());
  });

  it('refits the panels when the columns change and adds below the others', () => {
    const l = new LayoutStore(known, mem());
    l.edit('dashboard');
    l.setGrid({ columns: 6, rows: { mode: 'fixed', px: 88 }, gap: 12 });
    // Halved: Job 0+4 and Temperatures 4+5 become 0+2 and 2+3; a type's
    // minimum is scaled to the grid too (stage 4: Job's 3 of 12 columns is
    // 2 of 6), so they stay side by side.
    const [job, temps] = l.draft!.panels.slice(0, 2);
    expect([job, temps].map(({ x, w }) => [x, w])).toEqual([
      [0, 2],
      [2, 3],
    ]);
    expect(temps.y).toBe(job.y);
    l.setGrid({ columns: 4, rows: { mode: 'fixed', px: 88 }, gap: 12 });
    for (const p of l.draft!.panels) expect(p.x + p.w).toBeLessThanOrEqual(4);
    // A size in cells of 12 columns: 7 of 12 is 3 of 4.
    const p = l.add('job', { w: 7, h: 6 })!;
    expect(p).toMatchObject({ id: 'job-1', type: 'job', w: 3, h: 6 });
    // In the first free place: it covers no other panel, and no place
    // before it (reading order) was free.
    const others = l.draft!.panels.filter((q) => q.id !== p.id);
    const hits = (a: { x: number; y: number; w: number; h: number }) => others.some((q) => a.x < q.x + q.w && q.x < a.x + a.w && a.y < q.y + q.h && q.y < a.y + a.h);
    expect(hits(p)).toBe(false);
    for (let y = 0; y <= p.y; y++) for (let x = 0; x + 3 <= 4 && (y < p.y || x < p.x); x++) expect(hits({ x, y, w: 3, h: 6 }), `${x},${y}`).toBe(true);
  });

  it('never stores overlapping panels after a column change (any count, both ways)', () => {
    const overlapping = (ps: { x: number; y: number; w: number; h: number }[]) =>
      ps.some((a, i) => ps.some((b, k) => i !== k && a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h));
    for (let to = 1; to <= 24; to++) {
      const l = new LayoutStore(known, mem());
      l.edit('dashboard');
      l.setGrid({ columns: to, rows: { mode: 'fixed', px: 88 }, gap: 12 });
      expect(overlapping(l.draft!.panels), `12 -> ${to}`).toBe(false);
      l.setGrid({ columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 });
      expect(overlapping(l.draft!.panels), `12 -> ${to} -> 12`).toBe(false);
    }
    // The review's case: 12 -> 6 put Console (x 0, w 4) over Events (x 3).
    const l = new LayoutStore(known, mem());
    l.edit('dashboard');
    l.setGrid({ columns: 6, rows: { mode: 'fixed', px: 88 }, gap: 12 });
    l.save();
    expect(overlapping(l.doc.tabs[0].panels)).toBe(false);
  });

  it('moves overlapping panels of a stored document down on reading, with a notice', () => {
    const doc = { v: LAYOUT_VERSION, tabs: [{ id: 'dashboard', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels: [
      { id: 'a', type: 'job', x: 0, y: 0, w: 6, h: 4 },
      { id: 'b', type: 'job', x: 3, y: 2, w: 6, h: 4 },
    ] }] };
    const p = parseLayout(JSON.stringify(doc), known);
    if (p.kind !== 'ok') throw new Error(p.kind);
    expect(p.doc.tabs[0].panels.map(({ id, y }) => [id, y])).toEqual([['a', 0], ['b', 4]]);
    expect(p.problems.join()).toMatch(/overlapping panels moved down \(b\)/);
  });

  it('falls back to the default on a corrupt store without losing the text', () => {
    const bad = '{"v":1,"tabs":[{"id":"dashb';
    const s = mem({ [LAYOUT_KEY]: bad });
    const l = new LayoutStore(known, s);
    expect(l.tab('dashboard')).toEqual(defaultDashboard());
    expect(l.notice).toMatch(/cannot be read/);
    expect(s.data[LAYOUT_KEY]).toBe(bad);
    expect(s.data[UNREADABLE_KEY]).toBe(bad);
    // Export gives the stored text back.
    expect(l.exportText()).toBe(bad);
  });

  it('keeps a newer stored version until a Save replaces it', () => {
    const newer = JSON.stringify({ v: LAYOUT_VERSION + 1, tabs: [{ id: 'dashboard', what: 'not known' }] });
    const s = mem({ [LAYOUT_KEY]: newer });
    const l = new LayoutStore(known, s);
    expect(l.newer).toBe(true);
    expect(l.notice).toMatch(/newer/);
    expect(l.tab('dashboard')).toEqual(defaultDashboard());
    expect(l.exportText()).toBe(newer);
    l.edit('dashboard');
    l.cancel();
    expect(s.data[LAYOUT_KEY]).toBe(newer);
    l.edit('dashboard');
    // Not without being asked.
    expect(l.save()).toMatchObject({ ok: false, why: 'newer' });
    expect(s.data[LAYOUT_KEY]).toBe(newer);
    expect(l.editing).toBe(true);
    expect(l.save(true)).toEqual({ ok: true });
    expect(stored(s).v).toBe(LAYOUT_VERSION);
    expect(l.newer).toBe(false);
  });

  it('a Save the browser refuses says so and keeps edit mode and the draft', () => {
    const s = mem();
    const full: Storage = { getItem: s.getItem, setItem: () => { throw new DOMException('exceeded the quota', 'QuotaExceededError'); } };
    const l = new LayoutStore(known, full);
    l.edit('dashboard');
    l.remove('events');
    const r = l.save();
    expect(r).toMatchObject({ ok: false, why: 'failed' });
    expect(!r.ok && r.message).toMatch(/Not saved: .*storage is full or turned off.*exceeded the quota/);
    expect(l.editing).toBe(true);
    expect(l.draft!.panels.map((p) => p.id)).not.toContain('events');
    // No storage at all (a browser with it off): the same.
    const none = new LayoutStore(known, null);
    none.edit('dashboard');
    expect(none.save()).toMatchObject({ ok: false, why: 'failed' });
    expect(none.editing).toBe(true);
  });

  it('asks before replacing a layout another tab saved meanwhile, and follows it outside edit mode', () => {
    const s = mem();
    const listeners: ((e: Event) => void)[] = [];
    const win = { addEventListener: (_t: string, f: (e: Event) => void) => void listeners.push(f) } as unknown as Window;
    const a = new LayoutStore(known, s, win);
    const b = new LayoutStore(known, s, null);
    a.edit('dashboard');
    a.remove('console');
    // The other tab saves first.
    b.edit('dashboard');
    b.remove('toolhead');
    expect(b.save()).toEqual({ ok: true });
    const theirs = s.data[LAYOUT_KEY];
    listeners.forEach((f) => f({ key: LAYOUT_KEY } as StorageEvent));
    expect(a.elsewhere).toBe(true);
    expect(a.save()).toMatchObject({ ok: false, why: 'changed' });
    expect(s.data[LAYOUT_KEY]).toBe(theirs);
    // Also without the event (compare before writing).
    const c = new LayoutStore(known, s, null);
    c.edit('dashboard');
    b.edit('dashboard');
    b.remove('files');
    b.save();
    expect(c.save()).toMatchObject({ ok: false, why: 'changed' });
    // Replacing when asked.
    expect(a.save(true)).toEqual({ ok: true });
    expect(stored(s).tabs[0].panels.map((p: { id: string }) => p.id)).toContain('toolhead');
    // Outside edit mode another tab's Save is shown at once.
    b.edit('dashboard');
    b.remove('machine');
    b.save(true);
    listeners.forEach((f) => f({ key: LAYOUT_KEY } as StorageEvent));
    expect(a.tab('dashboard').panels.map((p) => p.id)).not.toContain('machine');
  });

  it('a panel option change outside edit mode never overwrites a newer stored layout', () => {
    const newer = JSON.stringify({ v: LAYOUT_VERSION + 1, tabs: [] });
    const s = mem({ [LAYOUT_KEY]: newer });
    const l = new LayoutStore(known, s, null);
    const r = l.setPanel('machine', { view: 'advanced' });
    expect(r).toMatchObject({ ok: false, why: 'newer' });
    expect(s.data[LAYOUT_KEY]).toBe(newer);
    expect(l.editing).toBe(false);
    // Held on this page, and said.
    expect(l.tab('dashboard').panels.find((p) => p.id === 'machine')?.view).toBe('advanced');
    expect(l.notice).toMatch(/not stored/);
    // Nothing in the way: written at once.
    const s2 = mem();
    const l2 = new LayoutStore(known, s2, null);
    expect(l2.setPanel('machine', { view: 'advanced' })).toEqual({ ok: true });
    expect(stored(s2).tabs[0].panels.find((p: { id: string }) => p.id === 'machine')?.view).toBe('advanced');
  });

  it('keeps an unknown panel through edit and save', () => {
    const cam = { id: 'cam', type: 'camera', x: 0, y: 40, w: 4, h: 3, view: 'basic', options: { url: 'x' } };
    const s = mem({ [LAYOUT_KEY]: doc([...defaultDashboard().panels, cam]) });
    const l = new LayoutStore(known, s);
    l.edit('dashboard');
    l.place([{ id: 'job', x: 5, y: 1, w: 7, h: 6 }]);
    l.save();
    expect(stored(s).tabs[0].panels.find((p) => p.id === 'cam')).toEqual(cam);
  });

  it('imports a file into the draft and exports what Save would write', () => {
    const s = mem();
    const l = new LayoutStore(known, s);
    l.edit('dashboard');
    const one = JSON.parse(doc([{ id: 'j', type: 'job', x: 0, y: 0, w: 5, h: 4, view: 'basic', options: {} }], { columns: 8, rows: { mode: 'fit', count: 5 }, gap: 6 }));
    const text = JSON.stringify({ ...one, tabs: [...one.tabs, defaultMonitor(), defaultCalibrate()] });
    expect(l.importText(text)).toBeNull();
    expect(l.draft?.grid).toEqual({ columns: 8, rows: { mode: 'fit', count: 5 }, gap: 6 });
    // The round trip: the exported text is the imported document.
    expect(JSON.parse(l.exportText())).toEqual(JSON.parse(text));
    expect(s.data[LAYOUT_KEY]).toBeUndefined();
    l.save();
    expect(stored(s)).toEqual(JSON.parse(text));
    expect(l.importText('nonsense')).toMatch(/^Not a layout/);
    expect(l.importText(JSON.stringify({ v: 99, tabs: [] }))).toMatch(/version 99/);
  });
});

describe('withView: growth and return (review of K-845)', () => {
  const P = (id: string, type: string, x: number, y: number, w: number, h: number): PanelPlace => ({ id, type, x, y, w, h, view: 'basic', options: {} });
  const tab = (panels: PanelPlace[], rows: TabLayout['grid']['rows'] = { mode: 'fixed', px: 88 }): TabLayout => ({ id: 't', name: 't', icon: 'x', grid: { columns: 12, rows, gap: 12 }, panels });
  const places = (t: TabLayout) => t.panels.map((q) => [q.id, q.x, q.y, q.w, q.h]);
  const roundTrip = (t: TabLayout, id: string) => {
    const g = withView(t, id, 'advanced', known);
    const b = withView(g, id, 'basic', known);
    expect(places(b)).toEqual(places(t));
    expect(b.panels.find((q) => q.id === id)).not.toHaveProperty('restore');
    return g;
  };

  it('does not widen over a neighbour that starts lower: grows down only, the neighbour stays', () => {
    const t = tab([P('th', 'toolhead', 0, 0, 4, 4), P('c', 'console', 4, 1, 4, 4)]);
    const g = roundTrip(t, 'th');
    expect(places(g)).toEqual([
      ['th', 0, 0, 4, 8],
      ['c', 4, 1, 4, 4],
    ]);
  });

  it('puts the panels it pushed down back when it returns to basic', () => {
    const t = tab([P('th', 'toolhead', 0, 0, 4, 4), P('c', 'console', 0, 4, 4, 4), P('j', 'job', 0, 8, 4, 5)]);
    const g = roundTrip(t, 'th');
    expect(places(g)).toEqual([
      ['th', 0, 0, 5, 8],
      ['c', 0, 8, 4, 4],
      ['j', 0, 12, 4, 5],
    ]);
  });

  it('leaves a pushed panel the user moved since where they put it', () => {
    const t = tab([P('th', 'toolhead', 0, 0, 4, 4), P('c', 'console', 0, 4, 4, 4)]);
    const g = withView(t, 'th', 'advanced', known);
    const moved = { ...g, panels: g.panels.map((q) => (q.id === 'c' ? { ...q, y: 20 } : q)) };
    expect(places(withView(moved, 'th', 'basic', known))).toEqual([
      ['th', 0, 0, 4, 4],
      ['c', 0, 20, 4, 4],
    ]);
  });

  it('gives back its x at the right edge', () => {
    const t = tab([P('lt', 'livetune', 9, 0, 3, 5)]);
    expect(places(roundTrip(t, 'lt'))).toEqual([['lt', 8, 0, 4, 10]]);
  });

  it('grows at most to the rows that fit in a fit-rows tab', () => {
    const t = tab([P('th', 'toolhead', 0, 0, 4, 4)], { mode: 'fit', count: 6 });
    expect(places(roundTrip(t, 'th'))).toEqual([['th', 0, 0, 5, 6]]);
  });

  it('reads a damaged restore record without failing', () => {
    const t = tab([{ ...P('th', 'toolhead', 0, 0, 5, 8), view: 'advanced', restore: { w: 'x', h: null, moved: { c: ['a', 3] }, gx: 0, x: -4 } }, P('c', 'console', 0, 8, 4, 4)]);
    const b = withView(t, 'th', 'basic', known);
    expect(b.panels[1]).toMatchObject({ y: 8 });
    expect(b.panels[0].view).toBe('basic');
  });
});

// Fix round of stage 3, finding 3: Reset on a tab from an imported file
// made the draft the Dashboard, and Save then replaced the user's
// Dashboard. Finding 12: a document without a shipped tab, two tabs named
// alike. Hostile files are read with repairs, never into another tab.
describe('imported tabs', () => {
  const garage = { id: 'garage', name: 'Garage', icon: 'activity', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels: [{ id: 'j', type: 'job', x: 0, y: 0, w: 4, h: 5, view: 'basic', options: {} }] };
  const file = (tabs: unknown[]) => JSON.stringify({ v: LAYOUT_VERSION, tabs });
  const stored = (s: Storage & { data: Record<string, string> }) => JSON.parse(s.data[LAYOUT_KEY]) as LayoutDoc;

  it('Reset on a tab that is not shipped empties that tab and never touches another', () => {
    const s = mem();
    const l = new LayoutStore(known, s);
    const dash = { ...defaultDashboard(), panels: defaultDashboard().panels.slice(0, 2) };
    l.edit('dashboard');
    expect(l.importText(file([dash, garage, defaultMonitor(), defaultCalibrate()]))).toBeNull();
    l.save();
    l.edit('garage');
    l.reset();
    expect(l.draft).toMatchObject({ id: 'garage', name: 'Garage', icon: 'activity', panels: [] });
    l.save();
    const t = stored(s).tabs as TabLayout[];
    // Stage 4: an import merges (a new tab goes after this layout's).
    expect(t.map((x) => `${x.id}:${x.panels.length}`)).toEqual(['dashboard:2', 'monitor:' + defaultMonitor().panels.length, 'calibrate:1', 'garage:0']);
  });

  it('importing while a tab the file lacks is edited keeps that tab as it is', () => {
    const s = mem();
    const l = new LayoutStore(known, s);
    l.edit('dashboard');
    l.importText(file([defaultDashboard(), garage]));
    l.save();
    l.edit('garage');
    // The shipped tabs that reading the one-tab file adds are not the file's: no repair said, none replaced.
    expect(l.importText(file([{ ...defaultDashboard(), panels: [] }]))).toBeNull();
    expect(l.draft).toMatchObject({ id: 'garage', panels: garage.panels.map((p) => ({ id: p.id })) });
    l.save();
    const t = stored(s).tabs as TabLayout[];
    expect(t.find((x) => x.id === 'dashboard')!.panels).toEqual([]);
    expect(t.find((x) => x.id === 'garage')!.panels).toHaveLength(1);
  });

  it('reads hostile files with repairs: duplicate ids, bad ids, a shipped name, wrong types, too many, too large', () => {
    const p = parseLayout(
      file([
        garage,
        { ...garage, name: 'Garage two' },
        { ...garage, id: '../../etc', name: 'x' },
        { ...garage, id: 'control' },
        { ...garage, id: 'Big Tab' },
        { ...garage, id: 'mine', name: 'Monitor' },
        { id: 'odd', name: 7, icon: { x: 1 }, grid: 'wide', panels: 'none' },
        { id: 42 },
        'a string',
        { ...defaultDashboard(), name: 'Garage' },
        ...Array.from({ length: 30 }, (_, i) => ({ ...garage, id: `t${i}`, name: `T${i}` })),
      ]),
      known,
    );
    if (p.kind !== 'ok') throw new Error(p.kind);
    const ids = p.doc.tabs.map((t) => t.id);
    expect(ids.filter((i) => i === 'garage')).toHaveLength(1);
    expect(ids).not.toContain('../../etc');
    expect(ids).not.toContain('control');
    expect(ids).not.toContain('Big Tab');
    expect(ids.length).toBeLessThanOrEqual(16 + 2);
    for (const id of ['dashboard', 'monitor', 'calibrate']) expect(ids).toContain(id);
    // No two tabs share a name; the shipped names stay the shipped tabs'.
    const names = p.doc.tabs.map((t) => t.name.toLowerCase());
    expect(new Set(names).size).toBe(names.length);
    expect(p.doc.tabs.find((t) => t.name === 'Monitor')!.id).toBe('monitor');
    expect(p.doc.tabs.find((t) => t.id === 'mine')!.name).toBe('Monitor (mine)');
    // Wrong types: defaults, nothing thrown.
    expect(p.doc.tabs.find((t) => t.id === 'odd')).toMatchObject({ name: 'odd', icon: 'layout-grid', panels: [] });
    expect(p.problems.join('\n')).toMatch(/not a tab id/);
    // Too many panels on a tab: the rest left out.
    const many = parseLayout(file([{ ...garage, panels: Array.from({ length: 200 }, (_, i) => ({ id: `p${i}`, type: 'job', x: 0, y: i * 5, w: 4, h: 5 })) }]), known);
    if (many.kind !== 'ok') throw new Error(many.kind);
    expect(many.doc.tabs.find((t) => t.id === 'garage')!.panels).toHaveLength(64);
    // Too large a file: refused before parsing.
    const l = new LayoutStore(known, mem());
    l.edit('dashboard');
    expect(l.importText(' '.repeat(600 * 1024))).toMatch(/^Not a layout: the file is/);
    expect(l.draft?.id).toBe('dashboard');
  });

  it('a version 2 document without tabs gains every shipped tab', () => {
    const l = new LayoutStore(known, mem({ [LAYOUT_KEY]: JSON.stringify({ v: 2, tabs: [] }) }));
    expect(l.doc.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate']);
  });

  // Stage 3 delta review, findings 6, 7 and 11.
  describe('limits and repairs (delta review)', () => {
    const grid = { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 };
    const tab = (id: string, n = 1, name = id.toUpperCase()) => ({ id, name, icon: 'activity', grid, panels: Array.from({ length: n }, (_, i) => ({ id: `j${i}`, type: 'job', x: 0, y: i * 5, w: 4, h: 5, view: 'basic', options: {} })) });
    const file = (tabs: unknown[]) => JSON.stringify({ v: LAYOUT_VERSION, tabs });

    it('never leaves a shipped tab out for the cap, and holds at most 16 tabs', () => {
      const myDash = { ...defaultDashboard(), panels: defaultDashboard().panels.slice(0, 1) };
      const p = parseLayout(file([...Array.from({ length: 14 }, (_, i) => tab(`t${i}`)), defaultMonitor(), defaultCalibrate(), myDash]), known);
      if (p.kind !== 'ok') throw new Error(p.kind);
      // The user's Dashboard (1 panel) is kept; an own tab goes instead.
      expect(p.doc.tabs.find((t) => t.id === 'dashboard')!.panels).toHaveLength(1);
      expect(p.doc.tabs).toHaveLength(TABS_MAX);
      expect(p.problems.join()).not.toMatch(/dashboard/);
      expect(p.problems.join()).toMatch(/tab t13: more than 16 tabs/);
      // 16 own tabs, no shipped one: 13 kept, the 3 shipped added: 16.
      const q = parseLayout(file(Array.from({ length: 16 }, (_, i) => tab(`t${i}`))), known);
      if (q.kind !== 'ok') throw new Error(q.kind);
      expect(q.doc.tabs).toHaveLength(TABS_MAX);
      expect(q.doc.tabs.map((t) => t.id).filter((id) => ['dashboard', 'monitor', 'calibrate'].includes(id))).toHaveLength(3);
    });

    it('says "more than 64 panels" also after an invalid panel', () => {
      const t = tab('dashboard', 66, 'Dashboard');
      (t.panels as unknown[])[0] = { nope: 1 };
      const p = parseLayout(file([t]), known);
      if (p.kind !== 'ok') throw new Error(p.kind);
      expect(p.doc.tabs[0].panels).toHaveLength(64);
      expect(p.problems.join()).toMatch(/more than 64 panels/);
    });

    it('keeps the stored text before a repair, so the next automatic save loses nothing', () => {
      const dash2 = { ...defaultDashboard(), panels: defaultDashboard().panels.slice(0, 2) };
      const text = file([dash2, tab('Garage', 4, 'Shed'), tab('ok', 1, 'Ok'), defaultMonitor(), defaultCalibrate()]);
      const s = mem({ [LAYOUT_KEY]: text });
      const l = new LayoutStore(known, s);
      expect(l.notice).toMatch(/repaired on reading: .*Garage/);
      expect(l.notice).toMatch(new RegExp(`kept as ${BEFORE_REPAIR_KEY}`));
      expect(s.data[BEFORE_REPAIR_KEY]).toBe(text);
      // A view change outside edit mode writes the repaired document; the
      // text before the repair is still there, and said.
      const r = l.setPanel(l.doc.tabs[0].panels[0].id, { view: 'advanced' }, 'dashboard');
      expect(r.ok).toBe(true);
      expect(s.data[LAYOUT_KEY]).not.toContain('"Garage"');
      expect(s.data[BEFORE_REPAIR_KEY]).toBe(text);
      expect(l.notice).toMatch(new RegExp(`before the repair is kept as ${BEFORE_REPAIR_KEY}`));
      // Read again: no repair, no notice, the copy untouched.
      const l2 = new LayoutStore(known, s);
      expect(l2.notice).toBeNull();
      expect(s.data[BEFORE_REPAIR_KEY]).toBe(text);
    });

    it('says when the copy before a repair could not be kept', () => {
      const text = file([tab('Garage', 1), defaultDashboard(), defaultMonitor(), defaultCalibrate()]);
      const data: Record<string, string> = { [LAYOUT_KEY]: text };
      const s: Storage = {
        getItem: (k) => data[k] ?? null,
        setItem: (k, v) => {
          if (k === BEFORE_REPAIR_KEY) throw new Error('full');
          data[k] = v;
        },
      };
      const l = new LayoutStore(known, s);
      expect(l.notice).toMatch(/could not keep a copy/);
    });

    it('refuses a file one character over the limit as larger than 512 kB', () => {
      const l = new LayoutStore(known, mem());
      l.edit('dashboard');
      expect(l.importText('x'.repeat(IMPORT_MAX_CHARS + 1))).toBe('Not a layout: the file is larger than 512 kB, the most a layout may be.');
    });
  });
});
