// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The panel frame and the Dashboard in jsdom: a panel's wants live and
// die with it, a panel that throws shows its error in its own frame, an
// unknown type is a placeholder, maximise and Esc, and edit mode (Edit
// layout, Save, Cancel; nothing moves outside it).
import { afterEach, beforeEach, describe, expect, it, vi, beforeAll } from 'vitest';
import { ALL_CHUNKS } from '../shell/chunk';
import { loadPanel } from './types';

import { flushSync, mount, unmount } from 'svelte';
import { ALL, delta, jobObj, serve } from '../api/objects-testkit';
import type { JobStatus } from '../api/types';
import fixture from '../api/fixture.json';
import type { ObjectValue } from '../api/types';
import { FakeSocket, tick } from '../calibration/testkit';
import { appContext, type App } from '../shell/app.svelte';
import { openApp } from '../shell/app-testkit';
import PanelFrame from './PanelFrame.svelte';
import TabPage from '../../routes/TabPage.svelte';
import Throws from './testing/Throws.svelte';
import PortThrows from './testing/PortThrows.svelte';
import { defaultDashboard, defaultLayout, layoutText, readingOrder, type PanelPlace } from './layout';
import { COLLAPSED_KEY } from './collapse.svelte';
import { addTab, deleteTab, GRID_PRESETS, oneTabDoc, renameTab } from './doc-ops';
import LayoutFiles from './LayoutFiles.svelte';
import { known, PANELS, PHONE, panelDef } from './registry';
import { LAYOUT_KEY, LayoutStore, layoutsContext } from './store.svelte';
import type { PanelDef } from './types';
import { askGuard } from '../control/ask.svelte';

// jsdom has no ResizeObserver (the frame measures its body with one).
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

window.matchMedia ??= ((q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;

const mounted: { c: object; app: App }[] = [];
// The parts loaded on demand, loaded first (as in a browser that has
// them already): the tests read the page synchronously.
beforeAll(async () => {
  await Promise.all([...ALL_CHUNKS.map((c) => c()), ...PANELS.filter((d) => ['machine', 'files', 'macros', 'fans', 'events'].includes(d.type)).map((d) => loadPanel(d))]);
});

beforeEach(() => localStorage.clear());
afterEach(() => {
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.app.stop();
  }
  document.body.innerHTML = '';
});

const selectOf = (s: FakeSocket) => (s.last('objects.subscribe').params as { select: Record<string, unknown> }).select;
const place = (type: string, id = type): PanelPlace => ({ id, type, x: 0, y: 0, w: 4, h: 4, view: 'basic', options: {} });

async function frame(def: PanelDef | null, p: PanelPlace, over: Record<string, ObjectValue> = {}) {
  const s = new FakeSocket();
  const app = openApp(s);
  await serve(s, over);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const props = $state({ app, def, place: p, maximised: false, onmaximise: (on: boolean) => (props.maximised = on) });
  const c = mount(PanelFrame, { target, props, context: new Map<unknown, unknown>([...appContext(app)]) });
  mounted.push({ c, app });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  return { s, app, c, target, q, props };
}

const machineButtons = (el: Element) => [...el.querySelectorAll('[data-type="machine"] button, button')].map((b) => b.textContent?.trim() ?? '');

describe('panel frame', () => {
  it('renders every panel type with no objects at all, and with each object absent', async () => {
    // The types loaded on demand (monitor, calibration) have their own tests.
    for (const def of PANELS.filter((p) => p.component)) {
      // Open, no snapshot yet: the panel's objects are all absent.
      const s = new FakeSocket();
      const app = openApp(s);
      const target = document.createElement('div');
      document.body.appendChild(target);
      const c = mount(PanelFrame, { target, props: { app, def, place: place(def.type) } });
      mounted.push({ c, app });
      flushSync();
      await tick();
      flushSync();
      expect(target.querySelector('[data-testid="panel-error"]'), def.type).toBeNull();
      // Each wanted object missing in turn (another printer's set).
      for (const id of Object.keys(ALL)) {
        const f = await frame(def, place(def.type), {});
        const s2 = f.s;
        void s2;
        f.app.store.onDelta({ seq: 99, generation: f.app.objs.generation ?? 0, changed: {}, added: [], removed: [id] });
        flushSync();
        expect(f.q('panel-error'), `${def.type} without ${id}`).toBeNull();
      }
    }
    // Every panel type, each with every object absent: slow under load.
  }, 30_000);

  it('registers the panel\'s wants while mounted and drops them after', async () => {
    const f = await frame(panelDef('livetune'), place('livetune'));
    // Mounting subscribed again, with the panel's objects.
    expect(f.s.of('objects.subscribe')).toHaveLength(2);
    await serve(f.s);
    expect(selectOf(f.s)).toHaveProperty('toolhead', ['part_fan']);
    void unmount(f.c);
    mounted.splice(0);
    await tick();
    expect(selectOf(f.s)).not.toHaveProperty('toolhead');
    f.app.stop();
  });

  it('puts a panel\'s own buttons in the header, not in edit mode', async () => {
    const f = await frame(panelDef('console'), place('console'));
    await tick();
    flushSync();
    const head = f.q('panel-head')!;
    expect(head.contains(f.q('console-filter'))).toBe(true);
    expect(head.contains(f.q('console-clear'))).toBe(true);
    (f.props as { editing?: boolean }).editing = true;
    flushSync();
    expect(f.q('console-clear')).toBeNull();
    // Nor while folded on a phone.
    Object.assign(f.props, { editing: false, phone: true });
    flushSync();
    expect(f.q('console-clear')).not.toBeNull();
    f.q('panel-fold')!.click();
    flushSync();
    expect(f.q('console-clear')).toBeNull();
    // The fold is kept outside the page: undone for the other tests.
    f.q('panel-fold')!.click();
  });

  it('Esc taken by the console line does not end maximise', async () => {
    const f = await frame(panelDef('console'), place('console'));
    f.props.maximised = true;
    flushSync();
    const esc = (el: Element) => {
      el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true }));
      flushSync();
    };
    esc(f.q('console-input')!);
    expect(f.props.maximised).toBe(true);
    esc(document.body);
    expect(f.props.maximised).toBe(false);
  });

  it('shows a panel that throws as an error in its own frame', async () => {
    const def: PanelDef = { ...panelDef('events')!, type: 'throws', title: 'Throws', component: Throws, want: { daemon: null } };
    const f = await frame(def, place('throws'), { daemon: ALL.daemon });
    await tick();
    flushSync();
    expect(f.q('panel-error')?.textContent).toMatch(/This panel stopped:.*the panel broke/);
    // The frame itself (title, maximise) still works.
    expect(f.q('panel-head')?.textContent).toMatch(/Throws/);
    expect(f.q('panel-maximise')).not.toBeNull();
  });

  it('shows an error of a part the panel attached (a connection callback) in its own frame', async () => {
    const def: PanelDef = { ...panelDef('events')!, type: 'port-throws', title: 'Port throws', component: PortThrows };
    const f = await frame(def, place('port-throws'), { daemon: ALL.daemon });
    const other = await frame(panelDef('toolhead'), place('toolhead'));
    void other;
    expect(f.q('port-throws')).not.toBeNull();
    const quiet = console.error;
    console.error = () => {};
    try {
      f.s.push(delta({ daemon: { queue_pending: 4 } }));
      flushSync();
    } finally {
      console.error = quiet;
    }
    expect(f.q('panel-error')?.textContent).toMatch(/This panel stopped:.*the model broke/);
    f.q('panel-error')!.querySelector('button')!.click();
    flushSync();
    expect(f.q('port-throws')).not.toBeNull();
  });

  it('loads the Calibration page inside its frame (its sections, its section from the address)', async () => {
    location.hash = '#/calibration?section=resonance';
    await panelDef('calibration')!.load!();
    const f = await frame(panelDef('calibration'), place('calibration'));
    expect(f.q('panel')?.dataset.type).toBe('calibration');
    // Loading, then the page: the procedure tabs, the one the address names selected.
    for (let i = 0; i < 200 && !f.q('calibration'); i++) {
      await new Promise((r) => setTimeout(r, 10));
      flushSync();
    }
    expect(f.q('calibration')).not.toBeNull();
    expect(f.q('panel-error')).toBeNull();
    const tabs = [...f.target.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
    expect(tabs.map((t) => t.textContent)).toEqual(['Heaters', 'Eddy probe', 'Bed mesh', 'Input shaper']);
    expect(tabs.find((t) => t.getAttribute('aria-selected') === 'true')?.textContent).toBe('Input shaper');
    // Another section named later is followed.
    location.hash = '#/calibration?section=eddy-probe';
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    flushSync();
    expect(tabs.find((t) => t.getAttribute('aria-selected') === 'true')?.textContent).toBe('Eddy probe');
    // The frame's title is not cut: the page's own heading is gone.
    expect(f.target.querySelector('h1')).toBeNull();
    location.hash = '';
  });

  it('keeps a panel of an unknown type as a placeholder', async () => {
    const f = await frame(null, place('camera', 'cam'));
    expect(f.q('panel-unknown')?.textContent).toMatch(/does not know the panel type camera/);
    expect(f.q('panel-head')?.textContent).toMatch(/Unknown panel: camera/);
  });

  it('maximises and returns on Esc', async () => {
    const f = await frame(panelDef('events'), place('events'));
    f.q('panel-maximise')!.click();
    flushSync();
    expect(f.props.maximised).toBe(true);
    window.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }));
    flushSync();
    expect(f.props.maximised).toBe(false);
  });

  it('has no basic/advanced switch where a panel has only one form', async () => {
    const f = await frame(panelDef('fans'), place('fans'));
    expect(f.target.querySelector('[role="radiogroup"][aria-label="View"]')).toBeNull();
  });
});

async function dashboard(tabId = 'dashboard', objects?: Record<string, ObjectValue>) {
  const s = new FakeSocket();
  const app = openApp(s);
  const layouts = new LayoutStore(known);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(TabPage, { target, props: { tabId }, context: new Map<unknown, unknown>([...appContext(app), layoutsContext(layouts)]) });
  mounted.push({ c, app });
  await serve(s, objects);
  // gridstack loads on demand: wait until it has taken the grid (it sets
  // `gridstack` on its element), however long the import takes.
  await vi.waitFor(() => expect((target.querySelector('[data-testid="grid"]') as { gridstack?: unknown } | null)?.gridstack).toBeTruthy(), { timeout: 5000 });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const qa = (id: string) => [...target.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`)];
  return { s, app, layouts, target, q, qa };
}

describe('a tab of the user’s', () => {
  it('deleted while shown: the question names it, then the page shows its neighbour on the right; Undo brings it back', async () => {
    const add = addTab(defaultLayout(), { name: 'Tune', icon: 'gauge', grid: GRID_PRESETS[0].grid, after: 'monitor' });
    if (!add.ok) throw new Error(add.why);
    localStorage.setItem(LAYOUT_KEY, JSON.stringify(add.doc));
    const d = await dashboard('tune');
    expect(d.layouts.doc.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'tune', 'calibrate']);
    d.layouts.edit('tune');
    flushSync();
    location.hash = '#/tune';
    const menu = d.q('tab-menu')!;
    menu.focus();
    menu.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    await tick();
    flushSync();
    // The question's guard is read when it opens.
    const g0 = askGuard.ms;
    askGuard.ms = 0;
    document.body.querySelector<HTMLElement>('[data-testid="tab-delete"]')!.click();
    await tick();
    flushSync();
    // In the menu, which stays open: the item itself confirms.
    const m = (id: string) => document.body.querySelector<HTMLElement>(`[data-testid="${id}"]`);
    expect(m('tab-delete-ask-text')!.textContent).toContain('“Tune” and its 0 panels');
    expect(m('tab-delete-ask-yes')!.textContent).toBe('Confirm');
    expect(d.layouts.shown.tabs).toHaveLength(4);
    m('tab-delete-ask-yes')!.click();
    askGuard.ms = g0;
    flushSync();
    expect(location.hash).toBe('#/calibrate');
    expect(d.layouts.shown.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'calibrate']);
    // Nothing stored until Save.
    expect(JSON.parse(localStorage.getItem(LAYOUT_KEY)!).tabs).toHaveLength(4);
    d.layouts.undo();
    expect(d.layouts.shown.tabs.map((t) => t.id)).toEqual(['dashboard', 'monitor', 'tune', 'calibrate']);
    d.layouts.cancel();
    location.hash = '';
  });
});

describe('Dashboard', () => {
  it('shows the default panels, static outside edit mode', async () => {
    const d = await dashboard();
    expect(d.qa('panel').map((p) => p.dataset.type)).toEqual(defaultDashboard().panels.map((p) => p.type));
    expect(d.q('grid')?.classList.contains('grid-stack-static')).toBe(true);
    expect(d.q('edit-bar')).toBeNull();
    expect(d.q('panel-remove')).toBeNull();
  });

  it('edits: settings, remove, Cancel discards, Save keeps', async () => {
    const d = await dashboard();
    d.layouts.edit('dashboard');
    flushSync();
    expect(d.q('edit-bar')).not.toBeNull();
    expect(d.q('grid')?.classList.contains('grid-stack-static')).toBe(false);
    const removeType = (t: string) => d.qa('panel').find((p) => p.dataset.type === t)!.querySelector<HTMLElement>('[data-testid="panel-remove"]')!.click();
    removeType('machine');
    removeType('toolhead');
    flushSync();
    expect(d.qa('panel')).toHaveLength(7);
    // The selection without Machine and Toolhead is answered: the store
    // now holds Live tune's `toolhead` (only `part_fan`).
    await serve(d.s);
    expect(selectOf(d.s)).toHaveProperty('toolhead', ['part_fan']);
    // Cancel with changes asks first (stage 4); only its own button drops them.
    const g0 = askGuard.ms;
    askGuard.ms = 0;
    d.q('layout-cancel')!.click();
    flushSync();
    expect(d.q('edit-bar')).not.toBeNull();
    d.q('layout-cancel-ask-yes')!.click();
    askGuard.ms = g0;
    flushSync();
    expect(d.q('edit-bar')).toBeNull();
    expect(d.qa('panel')).toHaveLength(9);
    expect(localStorage.getItem(LAYOUT_KEY)).toBeNull();
    // Machine and Toolhead are back and work: never handed the partial
    // `toolhead`, then their own values once they arrive.
    expect(d.q('panel-error')).toBeNull();
    await serve(d.s);
    flushSync();
    expect(d.q('panel-error')).toBeNull();
    expect(machineButtons(d.target)).toEqual(expect.arrayContaining(['Recover', 'Reconnect…']));
    d.layouts.edit('dashboard');
    flushSync();
    const gap = d.q('grid-gap') as HTMLInputElement;
    gap.value = '20';
    gap.dispatchEvent(new Event('change', { bubbles: true }));
    removeType('macros');
    flushSync();
    d.q('layout-save')!.click();
    flushSync();
    const saved = JSON.parse(localStorage.getItem(LAYOUT_KEY)!);
    expect(saved.tabs[0].grid.gap).toBe(20);
    expect(saved.tabs[0].panels.map((p: PanelPlace) => p.type)).not.toContain('macros');
    expect(d.q('edit-bar')).toBeNull();
  });

  it('a panel added next to a field-limited want of the same object waits for its own fields', async () => {
    // Only Live tune (it follows `toolhead` with `part_fan` only), then
    // Machine (`toolhead` with `homed`) from the library.
    const doc = { v: 2, tabs: [{ id: 'dashboard', grid: { columns: 12, rows: { mode: 'fixed', px: 88 }, gap: 12 }, panels: [{ id: 'tune', type: 'livetune', x: 0, y: 0, w: 4, h: 5 }] }] };
    localStorage.setItem(LAYOUT_KEY, JSON.stringify(doc));
    const d = await dashboard();
    expect(selectOf(d.s)).toHaveProperty('toolhead', ['part_fan']);
    d.layouts.edit('dashboard');
    flushSync();
    d.q('library-toggle')!.click();
    flushSync();
    d.qa('library-item').find((i) => i.dataset.type === 'machine')!.click();
    flushSync();
    await tick();
    flushSync();
    const machine = () => d.qa('panel').find((p) => p.dataset.type === 'machine')!;
    expect(machine().querySelector('[data-testid="panel-error"]')).toBeNull();
    expect(machine().querySelector('[data-testid="panel-stale"]')).not.toBeNull();
    // No homed marks from the partial `toolhead`.
    expect(machine().querySelectorAll('.ax.on')).toHaveLength(0);
    await serve(d.s);
    flushSync();
    expect(machine().querySelector('[data-testid="panel-error"]')).toBeNull();
    expect(machineButtons(machine())).toEqual(expect.arrayContaining(['Recover', 'Reconnect…']));
    expect(machine().querySelectorAll('.ax.on')).toHaveLength(2);
  });

  it('the grid shows the document after a column change, after Save and after Cancel', async () => {
    const d = await dashboard();
    const gridEl = () => d.q('grid') as HTMLElement & { gridstack?: { getColumn(): number; engine: { nodes: { id?: string; x?: number; y?: number; w?: number; h?: number }[] } } };
    const shown = () =>
      Object.fromEntries(gridEl().gridstack!.engine.nodes.map((n) => [String(n.id), [n.x, n.y, n.w, n.h]]));
    const doc = (ps: PanelPlace[]) => Object.fromEntries(ps.map((p) => [p.id, [p.x, p.y, p.w, p.h]]));
    const columns = async (n: number) => {
      const c = d.q('grid-columns') as HTMLInputElement;
      c.value = String(n);
      c.dispatchEvent(new Event('change', { bubbles: true }));
      flushSync();
      await vi.waitFor(() => expect(gridEl().gridstack?.getColumn()).toBe(n), { timeout: 5000 });
      flushSync();
    };
    d.layouts.edit('dashboard');
    flushSync();
    for (const n of [5, 6, 12, 3]) {
      await columns(n);
      // What the edit shows is the draft, and has no overlap.
      expect(shown(), `${n} columns`).toEqual(doc(d.layouts.draft!.panels));
    }
    // Cancel with changes asks first (stage 4); only its own button drops them.
    const g0 = askGuard.ms;
    askGuard.ms = 0;
    d.q('layout-cancel')!.click();
    flushSync();
    expect(d.q('edit-bar')).not.toBeNull();
    d.q('layout-cancel-ask-yes')!.click();
    askGuard.ms = g0;
    flushSync();
    await vi.waitFor(() => expect(gridEl().gridstack?.getColumn()).toBe(12), { timeout: 5000 });
    expect(shown()).toEqual(doc(defaultDashboard().panels));
    // Save at 6 columns: the screen, the stored document and a reload agree.
    d.layouts.edit('dashboard');
    flushSync();
    await columns(6);
    const draft = doc(d.layouts.draft!.panels);
    d.q('layout-save')!.click();
    flushSync();
    expect(doc(JSON.parse(localStorage.getItem(LAYOUT_KEY)!).tabs[0].panels)).toEqual(draft);
    expect(shown()).toEqual(draft);
    const again = new LayoutStore(known);
    expect(doc(again.tab('dashboard').panels)).toEqual(draft);
  });

  it('crossing 900 px keeps the panels mounted (typed input stays)', async () => {
    const d = await dashboard();
    const input = () => d.target.querySelector<HTMLInputElement>('[data-type="console"] input')!;
    const before = input();
    before.value = 'M115 typed';
    before.dispatchEvent(new Event('input', { bubbles: true }));
    const width = window.innerWidth;
    try {
      for (const w of [800, 1440]) {
        Object.defineProperty(window, 'innerWidth', { configurable: true, value: w });
        window.dispatchEvent(new Event('resize'));
        flushSync();
        await tick();
        flushSync();
        expect(d.q('grid')!.classList.contains('one-col'), `${w}`).toBe(w < 900);
        expect(input(), `${w}`).toBe(before);
        expect(input().value).toBe('M115 typed');
      }
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: width });
    }
  });

  // Stage 5: the one column of a phone (mounted wide, then narrowed: the
  // helper waits for gridstack).
  async function phone<T>(f: (d: Awaited<ReturnType<typeof dashboard>>) => Promise<T>): Promise<T> {
    const width = window.innerWidth;
    const d = await dashboard();
    Object.defineProperty(window, 'innerWidth', { configurable: true, value: 390 });
    try {
      window.dispatchEvent(new Event('resize'));
      flushSync();
      await tick();
      flushSync();
      expect(d.q('grid')!.classList.contains('one-col')).toBe(true);
      return await f(d);
    } finally {
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: width });
      window.dispatchEvent(new Event('resize'));
      flushSync();
    }
  }

  it('on a phone: one column in reading order, the phone heights, no fold above 900 px', async () => {
    await phone(async (d) => {
      const order = d.qa('panel').map((p) => p.dataset.id);
      expect(order).toEqual(readingOrder(defaultDashboard().panels).map((p) => p.id));
      const body = (type: string) => d.target.querySelector<HTMLElement>(`[data-type="${type}"] .body`)!;
      expect(body('console').style.height).toBe(`${(PHONE.console as { fill: number }).fill}px`);
      expect(body('files').style.maxHeight).toBe(`${(PHONE.files as { cap: number }).cap}px`);
      expect(body('job').style.height).toBe('');
      expect(d.qa('panel-fold')).toHaveLength(order.length);
      // Back above 900 px: the grid's own sizes, no fold.
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 1440 });
      window.dispatchEvent(new Event('resize'));
      flushSync();
      expect(body('console').style.height).toBe('');
      expect(d.qa('panel-fold')).toHaveLength(0);
    });
  });

  it('on a phone: a tap on the title folds a panel, kept in this browser, the body still mounted', async () => {
    await phone(async (d) => {
      const fold = () => d.target.querySelector<HTMLButtonElement>('[data-type="console"] [data-testid="panel-fold"]')!;
      const input = d.target.querySelector<HTMLInputElement>('[data-type="console"] input')!;
      fold().click();
      flushSync();
      expect(fold().getAttribute('aria-expanded')).toBe('false');
      expect(d.target.querySelector<HTMLElement>('[data-type="console"] .body')!.hidden).toBe(true);
      expect(input.isConnected).toBe(true);
      expect(JSON.parse(localStorage.getItem(COLLAPSED_KEY)!)).toEqual(['dashboard/console']);
      // Another panel stays open.
      expect(d.target.querySelector<HTMLElement>('[data-type="job"] .body')!.hidden).toBe(false);
      fold().click();
      flushSync();
      expect(fold().getAttribute('aria-expanded')).toBe('true');
      expect(JSON.parse(localStorage.getItem(COLLAPSED_KEY)!)).toEqual([]);
    });
  });

  it('a stored fold is ignored above 900 px and holds again on a phone', async () => {
    await phone(async (d) => {
      const frame = () => d.target.querySelector<HTMLElement>('[data-type="console"]')!;
      const body = () => frame().querySelector<HTMLElement>('.body')!;
      frame().querySelector<HTMLButtonElement>('[data-testid="panel-fold"]')!.click();
      flushSync();
      expect(body().hidden).toBe(true);
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 1440 });
      window.dispatchEvent(new Event('resize'));
      flushSync();
      expect(body().hidden).toBe(false);
      expect(frame().classList.contains('folded')).toBe(false);
      // Still stored: back on a phone it is folded again.
      expect(JSON.parse(localStorage.getItem(COLLAPSED_KEY)!)).toEqual(['dashboard/console']);
      Object.defineProperty(window, 'innerWidth', { configurable: true, value: 390 });
      window.dispatchEvent(new Event('resize'));
      flushSync();
      expect(body().hidden).toBe(true);
      frame().querySelector<HTMLButtonElement>('[data-testid="panel-fold"]')!.click();
      flushSync();
    });
  });

  it('on a phone in edit mode: up and down instead of drag; the order moves in the document', async () => {
    await phone(async (d) => {
      d.layouts.edit('dashboard');
      flushSync();
      const ids = () => d.qa('panel').map((p) => p.dataset.id);
      const before = ids();
      expect(d.target.querySelector<HTMLButtonElement>(`[data-id="${before[0]}"] [data-testid="panel-up"]`)!.disabled).toBe(true);
      d.target.querySelector<HTMLButtonElement>(`[data-id="${before[0]}"] [data-testid="panel-down"]`)!.click();
      flushSync();
      expect(ids().slice(0, 2)).toEqual([before[1], before[0]]);
      expect(readingOrder(d.layouts.tab('dashboard').panels).map((p) => p.id).slice(0, 2)).toEqual([before[1], before[0]]);
      d.layouts.cancel();
      flushSync();
    });
  });

  it('adds a panel from the library', async () => {
    const d = await dashboard();
    d.layouts.edit('dashboard');
    flushSync();
    d.q('library-toggle')!.click();
    flushSync();
    const items = d.qa('library-item');
    expect(items.map((i) => i.dataset.type)).toContain('console');
    items.find((i) => i.dataset.type === 'console')!.click();
    flushSync();
    expect(d.qa('panel').filter((p) => p.dataset.type === 'console')).toHaveLength(2);
    expect(d.layouts.draft?.panels.at(-1)).toMatchObject({ id: 'console-1', type: 'console', x: 0, y: 13 });
  });
});

// Stage 4 review findings 1, 3 and 5, in the page.
describe('the layout stored elsewhere, and imports', () => {
  const shopText = () => {
    const r = addTab(defaultLayout(), { name: 'Shop', icon: 'box', grid: GRID_PRESETS[0].grid });
    if (!r.ok) throw new Error(r.why);
    return layoutText(r.doc);
  };

  it('Save after another browser tab saved asks in the page (never confirm()): take theirs, or keep mine', async () => {
    const native = vi.fn(() => true);
    vi.stubGlobal('confirm', native);
    const g0 = askGuard.ms;
    askGuard.ms = 0;
    try {
      const d = await dashboard();
      const press = (id: string) => {
        d.q(id)!.click();
        flushSync();
      };
      d.layouts.edit('dashboard');
      d.layouts.apply((x) => renameTab(x, 'dashboard', 'Mine'));
      flushSync();
      expect(d.q('layout-elsewhere')).toBeNull();
      localStorage.setItem(LAYOUT_KEY, shopText());
      d.layouts.changedElsewhere();
      flushSync();
      expect(d.q('layout-elsewhere')!.textContent).toMatch(/changed in another tab.*Save asks what to keep.*Cancel shows theirs/s);
      press('layout-save');
      expect(d.q('layout-replace-ask-yes')!.textContent).toBe('Confirm');
      expect(d.q('layout-conflict')!.textContent).toMatch(/replace theirs with yours.*take theirs.*export yours/s);
      expect(d.layouts.editing).toBe(true);
      expect(localStorage.getItem(LAYOUT_KEY)).toBe(shopText());
      // Export mine first: the draft as a file; Save stays armed.
      const url = vi.fn(() => 'blob:x');
      vi.stubGlobal('URL', Object.assign(Object.create(URL), { createObjectURL: url, revokeObjectURL: () => {} }));
      press('layout-replace-export');
      expect(url).toHaveBeenCalledTimes(1);
      expect(d.q('layout-replace-exported')).not.toBeNull();
      expect(d.q('layout-replace-ask')).not.toBeNull();
      // Take theirs asks once more, then drops this session and shows theirs.
      press('layout-replace-theirs');
      expect(d.q('layout-theirs-ask')).not.toBeNull();
      expect(d.layouts.editing).toBe(true);
      press('layout-theirs-ask-yes');
      expect(d.layouts.editing).toBe(false);
      expect(d.layouts.doc.tabs.map((t) => t.id)).toContain('shop');
      expect(d.layouts.doc.tabs[0].name).toBe('Dashboard');
      // Keep mine: replaces theirs.
      d.layouts.edit('dashboard');
      d.layouts.apply((x) => renameTab(x, 'dashboard', 'Mine'));
      d.layouts.apply((x) => deleteTab(x, 'shop'));
      flushSync();
      localStorage.setItem(LAYOUT_KEY, layoutText({ ...defaultLayout(), tabs: defaultLayout().tabs.map((t) => (t.id === 'monitor' ? { ...t, name: 'Theirs' } : t)) }));
      d.layouts.changedElsewhere();
      flushSync();
      press('layout-save');
      expect(d.q('layout-replace-ask')).not.toBeNull();
      press('layout-replace-ask-yes');
      expect(d.layouts.editing).toBe(false);
      const stored = JSON.parse(localStorage.getItem(LAYOUT_KEY)!) as ReturnType<typeof defaultLayout>;
      expect(stored.tabs.map((t) => t.name)).toEqual(['Mine', 'Monitor', 'Calibrate']);
      expect(native).not.toHaveBeenCalled();
    } finally {
      askGuard.ms = g0;
      vi.unstubAllGlobals();
    }
  });

  async function files() {
    const layouts = new LayoutStore(known);
    const target = document.createElement('div');
    document.body.appendChild(target);
    const c = mount(LayoutFiles, { target, props: { layouts, tabId: 'dashboard', inline: true } });
    mounted.push({ c, app: { stop() {} } as unknown as App });
    flushSync();
    const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
    const qa = (id: string) => [...target.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`)];
    const paste = (text: string) => {
      if (!q('layout-paste')) q('layout-paste-toggle')!.click();
      flushSync();
      const t = q('layout-paste') as HTMLTextAreaElement;
      t.value = text;
      t.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
      q('layout-paste-preview')!.click();
      flushSync();
    };
    return { layouts, target, q, qa, paste };
  }

  it('the preview says what a replaced or added tab becomes (hidden, panels) and the tabs shown; no tab shown is refused', async () => {
    const f = await files();
    f.paste(JSON.stringify({ v: 3, tabs: [{ id: 'dashboard', name: 'Spare ideas', icon: 'star', grid: GRID_PRESETS[0].grid, panels: [], hidden: true }, { id: 'garage', name: 'Garage', icon: 'box', grid: GRID_PRESETS[0].grid, panels: [], hidden: true }] }));
    expect(f.q('import-replaced')!.textContent).toBe('replaces Dashboard (as “Spare ideas”): 0 panels (9 now), hidden (shown now)');
    expect(f.q('import-added')!.textContent).toBe('adds Garage: 0 panels, hidden');
    expect(f.q('import-shown')!.textContent).toMatch(/^Tabs shown: 3 now, 2 after it\./);
    expect(f.q('import-refused')).toBeNull();
    // Only the Dashboard shown: the same file would leave none.
    f.layouts.edit('dashboard');
    f.layouts.apply((x) => deleteTab(x, 'monitor'));
    f.layouts.apply((x) => deleteTab(x, 'calibrate'));
    f.paste(JSON.stringify({ v: 3, tabs: [{ id: 'dashboard', name: 'Spare ideas', icon: 'star', grid: GRID_PRESETS[0].grid, panels: [], hidden: true }] }));
    expect(f.q('import-refused')!.textContent).toMatch(/no tab shown/);
    expect((f.q('import-apply') as HTMLButtonElement).disabled).toBe(true);
  });

  it('Apply after the layout changed since the preview applies nothing and shows the new preview to ask again', async () => {
    const g0 = askGuard.ms;
    askGuard.ms = 0;
    try {
      const f = await files();
      const r = addTab(defaultLayout(), { name: 'Garage', icon: 'wrench', grid: GRID_PRESETS[0].grid });
      if (!r.ok) throw new Error(r.why);
      f.paste(layoutText(oneTabDoc(r.doc, 'garage')!));
      expect(f.qa('import-added').map((e) => e.textContent)).toEqual(['adds Garage: 0 panels']);
      // Edited after the preview (the box is not modal): a tab with the file's id.
      f.layouts.edit('dashboard');
      f.layouts.apply((x) => addTab(x, { name: 'Garage', icon: 'box', grid: GRID_PRESETS[2].grid }));
      const draft = layoutText(f.layouts.draftDoc!);
      f.q('import-apply')!.click();
      flushSync();
      f.q('import-ask-yes')!.click();
      flushSync();
      expect(f.q('import-redone')!.textContent).toMatch(/changed since this preview/);
      expect(f.qa('import-added')).toEqual([]);
      expect(f.q('import-replaced')!.textContent).toMatch(/^replaces Garage/);
      expect(layoutText(f.layouts.draftDoc!)).toBe(draft);
      // Asked again: applied.
      f.q('import-apply')!.click();
      flushSync();
      f.q('import-ask-yes')!.click();
      flushSync();
      expect(f.q('import-message')!.textContent).toMatch(/^Applied from the pasted text: replaces “Garage”/);
    } finally {
      askGuard.ms = g0;
    }
  });
});

// Not checked by the stage 4 review: edit mode while printing. Entering
// it, Save and Cancel keep every panel mounted (a running upload, an
// armed question, a typed value, a calibration's controls live on); a
// question armed before is never answered by them; a panel whose
// calibration runs is not removed.
describe('edit mode while printing', () => {
  const printing = () => {
    const j = { ...(fixture.notifications.job.data as unknown as JobStatus), state: 'running', progress: 0.42, remaining_s: 5880 } as JobStatus;
    return { daemon: { ...(ALL.daemon as object), summary: 'printing', queue_running: 'job' } as unknown as ObjectValue, job: jobObj(j) };
  };

  it('entering edit mode, Save and Cancel remount no panel: the typed line, the armed question stay; nothing is sent', async () => {
    const g0 = askGuard.ms;
    askGuard.ms = 0;
    try {
      const d = await dashboard('dashboard', printing());
      await serve(d.s, printing());
      flushSync();
      const bodies = () => new Map(d.qa('panel').map((p) => [p.dataset.type, p.querySelector('.body')!.firstElementChild]));
      const input = d.target.querySelector<HTMLInputElement>('[data-type="console"] input')!;
      input.value = 'M117 typed';
      input.dispatchEvent(new Event('input', { bubbles: true }));
      d.q('job-cancel')!.click();
      flushSync();
      expect(d.q('job-cancel-ask')).not.toBeNull();
      const before = bodies();
      const sent = d.s.sent.length;
      d.layouts.edit('dashboard');
      flushSync();
      await tick();
      flushSync();
      d.q('layout-save')!.click();
      flushSync();
      d.layouts.edit('dashboard');
      flushSync();
      d.qa('panel').find((p) => p.dataset.type === 'macros')!.querySelector<HTMLElement>('[data-testid="panel-remove"]')!.click();
      flushSync();
      d.q('layout-cancel')!.click();
      flushSync();
      d.q('layout-cancel-ask-yes')!.click();
      flushSync();
      await tick();
      flushSync();
      const after = bodies();
      for (const [type, el] of before) if (type !== 'macros') expect(after.get(type), `${type} remounted`).toBe(el);
      expect(d.target.querySelector<HTMLInputElement>('[data-type="console"] input')).toBe(input);
      expect(input.value).toBe('M117 typed');
      // The question armed before: still there or withdrawn, never answered.
      expect(d.s.sent.slice(sent).map((r) => r.method).filter((m) => !['objects.list', 'objects.subscribe', 'subscribe', 'files.list', 'macros.list'].includes(m))).toEqual([]);
    } finally {
      askGuard.ms = g0;
    }
  });

  it('the Calibration panel is not removed while its calibration runs; the reason is said; once it ends, it is', async () => {
    const eddy = ALL['calibration.eddy'] as unknown as Record<string, unknown>;
    const d = await dashboard('calibrate', { 'calibration.eddy': eddy as unknown as ObjectValue });
    await serve(d.s, { 'calibration.eddy': eddy as unknown as ObjectValue });
    flushSync();
    d.layouts.edit('calibrate');
    flushSync();
    const remove = () => d.qa('panel').find((p) => p.dataset.type === 'calibration')!.querySelector<HTMLElement>('[data-testid="panel-remove"]')!.click();
    remove();
    flushSync();
    expect(d.q('panel-not-removed')!.textContent).toBe('Not removed: an eddy probe calibration is open in it. End it first (the panel\'s own controls), then remove the panel.');
    expect(d.layouts.draft!.panels.map((p) => p.type)).toEqual(['calibration']);
    // The session ends: the reason goes, and the removal works.
    d.s.push(delta({ 'calibration.eddy': { ...eddy, session: null } as unknown as ObjectValue }));
    await tick();
    flushSync();
    expect(d.q('panel-not-removed')).toBeNull();
    remove();
    flushSync();
    expect(d.layouts.draft!.panels).toEqual([]);
    d.layouts.cancel();
  });
});
