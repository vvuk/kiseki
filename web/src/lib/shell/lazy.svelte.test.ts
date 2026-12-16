// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
// @vitest-environment jsdom

// Parts loaded on demand (K-852): a chunk is imported once and a failure
// is forgotten; `Lazy` shows "Loading" only after a moment, a failure
// with Retry (which imports again), and the part itself once it came.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createRawSnippet, flushSync, mount, unmount } from 'svelte';
import Lazy from './Lazy.svelte';
import { chunk } from './chunk';
import { loadPanel, loadedPanel, type PanelDef } from '../panels/types';

afterEach(() => {
  document.body.innerHTML = '';
  vi.useRealTimers();
});

const tick = () => new Promise((r) => setTimeout(r, 0));

describe('chunk', () => {
  it('imports once, forgets a failure', async () => {
    let n = 0;
    let fail = true;
    const c = chunk(async () => {
      n++;
      if (fail) throw new Error('offline');
      return { v: n };
    });
    await expect(c()).rejects.toThrow('offline');
    expect(c.loaded()).toBeNull();
    fail = false;
    expect(await c()).toEqual({ v: 2 });
    expect(await c()).toEqual({ v: 2 });
    expect(n).toBe(2);
    expect(c.loaded()).toEqual({ v: 2 });
  });
});

describe('Lazy', () => {
  function rig(load: () => Promise<{ text: string }>) {
    const target = document.createElement('div');
    document.body.appendChild(target);
    const children = createRawSnippet((m: () => { text: string }) => ({ render: () => `<b data-testid="part">${m().text}</b>` }));
    const c = mount(Lazy<{ text: string }>, { target, props: { load: chunk(load), what: 'the part', children } });
    return { target, done: () => unmount(c) };
  }

  it('shows nothing for a fast load, then the part', async () => {
    const r = rig(async () => ({ text: 'here' }));
    await tick();
    flushSync();
    expect(r.target.querySelector('[data-testid="lazy-loading"]')).toBeNull();
    expect(r.target.querySelector('[data-testid="part"]')!.textContent).toBe('here');
    r.done();
  });

  it('says Loading only once the load has taken 300 ms', async () => {
    vi.useFakeTimers();
    let release: (() => void) | null = null;
    const r = rig(() => new Promise((ok) => (release = () => ok({ text: 'came' }))));
    const loading = () => r.target.querySelector('[data-testid="lazy-loading"]');
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    expect(loading()).toBeNull();
    await vi.advanceTimersByTimeAsync(290);
    flushSync();
    expect(loading()).toBeNull();
    await vi.advanceTimersByTimeAsync(20);
    flushSync();
    expect(loading()!.textContent).toMatch(/Loading the part/);
    release!();
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    expect(loading()).toBeNull();
    expect(r.target.querySelector('[data-testid="part"]')!.textContent).toBe('came');
    r.done();
  });

  it('a slow load says Loading; a failed one says so with Retry, which imports again', async () => {
    vi.useFakeTimers();
    let tries = 0;
    let release: (() => void) | null = null;
    const r = rig(
      () =>
        new Promise((ok, no) => {
          tries++;
          if (tries === 1) release = () => no(new Error('offline'));
          else ok({ text: 'came' });
        }),
    );
    await vi.advanceTimersByTimeAsync(400);
    flushSync();
    expect(r.target.querySelector('[data-testid="lazy-loading"]')!.textContent).toMatch(/Loading the part/);
    release!();
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    const failed = r.target.querySelector('[data-testid="lazy-failed"]')!;
    expect(failed.textContent).toMatch(/Could not load the part/);
    (r.target.querySelector('[data-testid="lazy-retry"]') as HTMLButtonElement).click();
    await vi.advanceTimersByTimeAsync(0);
    flushSync();
    expect(tries).toBe(2);
    expect(r.target.querySelector('[data-testid="part"]')!.textContent).toBe('came');
    r.done();
  });
});

describe('loadPanel', () => {
  it('a failed load is forgotten; a loaded one is at hand at once', async () => {
    let fail = true;
    const C = (() => {}) as unknown as NonNullable<PanelDef['component']>;
    const def = { type: 'x', load: async () => (fail ? Promise.reject(new Error('offline')) : { default: C }) } as unknown as PanelDef;
    await expect(loadPanel(def)).rejects.toThrow('offline');
    expect(loadedPanel(def)).toBeNull();
    fail = false;
    expect(await loadPanel(def)).toBe(C);
    expect(loadedPanel(def)).toBe(C);
  });
});
