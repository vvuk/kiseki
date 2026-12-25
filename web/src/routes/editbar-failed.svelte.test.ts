// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
// @vitest-environment jsdom

// Stage 5 fix round: the edit bar's chunk fails to load (a daemon updated
// under an open page). Edit mode then locks the grid (no move, no remove:
// nothing could be saved), the failure box offers Retry and Leave edit
// mode, the leave-page guard holds (it is in the main chunk), and Leave
// with unsaved changes asks; after a Retry that loads, the grid unlocks.
import { afterEach, beforeAll, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

const ctl = vi.hoisted(() => ({ fail: true }));
vi.mock('../lib/shell/chunk', async (orig) => {
  const m = await orig<typeof import('../lib/shell/chunk')>();
  return { ...m, editBarChunk: m.chunk(() => (ctl.fail ? Promise.reject(new Error('404')) : import('../lib/panels/EditBar.svelte'))) };
});

import { libraryChunk, layoutFilesChunk } from '../lib/shell/chunk';
import { serve } from '../lib/api/objects-testkit';
import { FakeSocket, tick } from '../lib/calibration/testkit';
import { appContext } from '../lib/shell/app.svelte';
import { openApp } from '../lib/shell/app-testkit';
import { known, PANELS } from '../lib/panels/registry';
import { loadPanel } from '../lib/panels/types';
import { LayoutStore, layoutsContext } from '../lib/panels/store.svelte';
import TabPage from './TabPage.svelte';

globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
} as unknown as typeof ResizeObserver;
window.matchMedia ??= ((q: string) => ({ matches: false, media: q, addEventListener() {}, removeEventListener() {} })) as unknown as typeof window.matchMedia;

beforeAll(async () => {
  await Promise.all([libraryChunk(), layoutFilesChunk(), ...PANELS.filter((d) => ['machine', 'files', 'macros', 'fans', 'events'].includes(d.type)).map((d) => loadPanel(d))]);
});
const done: (() => void)[] = [];
afterEach(() => {
  for (const f of done.splice(0)) f();
  document.body.innerHTML = '';
  localStorage.clear();
});

it('the edit bar failing to load: the grid stays locked, Retry, Leave edit mode, the page guard', async () => {
  const s = new FakeSocket();
  const app = openApp(s);
  const layouts = new LayoutStore(known);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(TabPage, { target, props: { tabId: 'dashboard' }, context: new Map<unknown, unknown>([...appContext(app), layoutsContext(layouts)]) });
  done.push(() => {
    void unmount(c);
    app.stop();
  });
  await serve(s, {});
  await vi.waitFor(() => expect((target.querySelector('[data-testid="grid"]') as { gridstack?: unknown } | null)?.gridstack).toBeTruthy(), { timeout: 5000 });
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const n = layouts.shown.tabs[0].panels.length;

  layouts.edit('dashboard');
  flushSync();
  await vi.waitFor(() => expect(q('lazy-failed')).not.toBeNull());
  // Locked: no frame offers remove or move.
  expect(q('panel-remove')).toBeNull();
  expect(q('panel-up')).toBeNull();
  expect(q('lazy-close')!.textContent).toBe('Leave edit mode');
  // The page guard holds although the edit bar is missing.
  // (A change of the session, as one made on another tab would be.)
  layouts.remove(layouts.shown.tabs[0].panels[0].id, 'dashboard');
  flushSync();
  expect(layouts.dirty).toBe(true);
  const ev = new Event('beforeunload', { cancelable: true });
  window.dispatchEvent(ev);
  expect(ev.defaultPrevented).toBe(true);
  // Leave edit mode with unsaved changes: asked, never silently dropped.
  q('lazy-close')!.click();
  flushSync();
  expect(layouts.editing).toBe(true);
  expect(q('leave-ask')).not.toBeNull();
  q('leave-ask-no')!.click();
  flushSync();
  expect(q('leave-ask')).toBeNull();
  expect(layouts.dirty).toBe(true);
  // Retry while it still fails: the box again; once it loads, unlocked.
  q('lazy-retry')!.click();
  flushSync();
  await vi.waitFor(() => expect(q('lazy-failed')).not.toBeNull());
  ctl.fail = false;
  q('lazy-retry')!.click();
  flushSync();
  await vi.waitFor(() => expect(q('edit-bar')).not.toBeNull());
  await tick();
  flushSync();
  expect(q('panel-remove')).not.toBeNull();
  expect(layouts.shown.tabs[0].panels.length).toBe(n - 1);
  // Discard from the question: edit mode left, the change gone.
  layouts.cancel();
  flushSync();
  expect(layouts.editing).toBe(false);
});

it('Leave edit mode without changes leaves at once', async () => {
  ctl.fail = true;
  const s = new FakeSocket();
  const app = openApp(s);
  const layouts = new LayoutStore(known);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(TabPage, { target, props: { tabId: 'dashboard' }, context: new Map<unknown, unknown>([...appContext(app), layoutsContext(layouts)]) });
  done.push(() => {
    void unmount(c);
    app.stop();
  });
  await serve(s, {});
  // The chunk loaded in the first test stays loaded: a fresh failing one
  // is not possible here, so this checks the question's other branch on
  // the store alone.
  layouts.edit('dashboard');
  flushSync();
  expect(layouts.dirty).toBe(false);
  const ev = new Event('beforeunload', { cancelable: true });
  window.dispatchEvent(ev);
  expect(ev.defaultPrevented).toBe(false);
});
