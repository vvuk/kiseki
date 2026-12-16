// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The panel frame and the Dashboard in jsdom: a panel's wants live and
// die with it, a panel that throws shows its error in its own frame, an
// unknown type is a placeholder, maximise and Esc, and edit mode (Edit
// layout, Save, Cancel; nothing moves outside it).
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import { ALL, delta, serve } from '../api/objects-testkit';
import type { ObjectValue } from '../api/types';
import { FakeSocket, tick } from '../calibration/testkit';
import { appContext, type App } from '../shell/app.svelte';
import { openApp } from '../shell/app-testkit';
import PanelFrame from './PanelFrame.svelte';
import TabPage from '../../routes/TabPage.svelte';
import Throws from './testing/Throws.svelte';
import PortThrows from './testing/PortThrows.svelte';
import { defaultDashboard, type PanelPlace } from './layout';
import { known, PANELS, panelDef } from './registry';
import { LAYOUT_KEY, LayoutStore, layoutsContext } from './store.svelte';
import type { PanelDef } from './types';

// jsdom has no ResizeObserver (the frame measures its body with one).
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;

window.matchMedia ??= ((q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;

const mounted: { c: object; app: App }[] = [];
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
  });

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
    expect(tabs.map((t) => t.textContent)).toEqual(['Eddy probe', 'Resonance']);
    expect(tabs.find((t) => t.getAttribute('aria-selected') === 'true')?.textContent).toBe('Resonance');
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

async function dashboard() {
  const s = new FakeSocket();
  const app = openApp(s);
  const layouts = new LayoutStore(known);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(TabPage, { target, props: { tabId: 'dashboard' }, context: new Map<unknown, unknown>([...appContext(app), layoutsContext(layouts)]) });
  mounted.push({ c, app });
  await serve(s);
  // gridstack loads on demand: wait until it has taken the grid (it sets
  // `gridstack` on its element), however long the import takes.
  await vi.waitFor(() => expect((target.querySelector('[data-testid="grid"]') as { gridstack?: unknown } | null)?.gridstack).toBeTruthy(), { timeout: 5000 });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const qa = (id: string) => [...target.querySelectorAll<HTMLElement>(`[data-testid="${id}"]`)];
  return { s, app, layouts, target, q, qa };
}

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
    d.q('layout-cancel')!.click();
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
    d.q('layout-cancel')!.click();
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
