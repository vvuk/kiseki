// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The speed and flow sliders: sent on release only, values from the object.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import fixture from '../api/fixture.json';
import { delta, serve } from '../api/objects-testkit';
import { FakeSocket } from '../calibration/testkit';
import FactorControls from './FactorControls.svelte';
import { openApp } from '../shell/app-testkit';

const WANT = { factors: null };
const tick = () => new Promise<void>((r) => queueMicrotask(r));
// Fake timers after the page is up (the test kit waits on real ones).
const fakeTimers = () => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
const mounted: { c: object; view: { stop(): void } }[] = [];
afterEach(() => {
  vi.useRealTimers();
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.view.stop();
  }
  document.body.innerHTML = '';
});

async function page(enabled = true) {
  const s = new FakeSocket();
  const view = openApp(s);
  view.attach({}, WANT);
  await serve(s);
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(FactorControls, {
    target,
    props: {
      app: view,
      get objs() {
        return view.objs.narrow(WANT);
      },
      enabled,
    },
  });
  mounted.push({ c, view });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLInputElement>(`[data-testid="${id}"]`)!;
  const text = (id: string) => target.querySelector(`[data-testid="${id}"]`)!.textContent;
  return { s, view, q, text };
}
const fire = (el: Element, type: string, value?: string) => {
  if (value !== undefined) (el as HTMLInputElement).value = value;
  el.dispatchEvent(new Event(type, { bubbles: true }));
  flushSync();
};
const count = (s: FakeSocket) => s.sent.filter((m) => m.method === 'factors.set').length;

describe('factor controls', () => {
  it('shows the values of the factors object', async () => {
    const p = await page();
    expect(p.text('speed-value')).toBe('90 %');
    expect(p.text('flow-value')).toBe('105 %');
    expect(p.q('speed-slider').value).toBe('90');
    p.s.push(delta({ factors: { speed: 120 } }));
    flushSync();
    expect(p.text('speed-value')).toBe('120 %');
    expect(p.text('flow-value')).toBe('105 %');
  });

  it('sends nothing while dragging and one request on release', async () => {
    const p = await page();
    p.q('speed-slider').dispatchEvent(new Event('pointerdown', { bubbles: true }));
    for (const v of ['95', '100', '110']) fire(p.q('speed-slider'), 'input', v);
    expect(count(p.s)).toBe(0);
    // The number is the object's, not the slider's position.
    expect(p.text('speed-value')).toBe('90 %');
    fire(p.q('speed-slider'), 'change');
    expect(count(p.s)).toBe(1);
    expect(p.s.last('factors.set').params).toEqual({ speed: 110 });
    // Not disabled while pending (the keyboard keeps its focus).
    expect(p.q('speed-slider').disabled).toBe(false);
    p.s.push({ id: p.s.last('factors.set').id, result: fixture.results['factors.set'] });
    await tick();
    await tick();
    flushSync();
    p.q('flow-slider').dispatchEvent(new Event('pointerdown', { bubbles: true }));
    fire(p.q('flow-slider'), 'input', '80');
    fire(p.q('flow-slider'), 'change');
    expect(p.s.last('factors.set').params).toEqual({ flow: 80 });
    expect(count(p.s)).toBe(2);
  });

  it('keeps the thumb where the user dragged it when a delta arrives', async () => {
    const p = await page();
    p.q('speed-slider').dispatchEvent(new Event('pointerdown', { bubbles: true }));
    fire(p.q('speed-slider'), 'input', '150');
    p.s.push(delta({ factors: { speed: 120 } }));
    flushSync();
    expect(p.q('speed-slider').value).toBe('150');
    expect(p.text('speed-value')).toBe('120 %');
    fire(p.q('speed-slider'), 'change');
    expect(p.s.last('factors.set').params).toEqual({ speed: 150 });
    // Answered: the thumb follows the object again.
    p.s.push({ id: p.s.last('factors.set').id, result: fixture.results['factors.set'] });
    await tick();
    await tick();
    flushSync();
    p.s.push(delta({ factors: { speed: 130 } }));
    flushSync();
    expect(p.q('speed-slider').value).toBe('130');
  });

  it('sends a run of arrow presses once, after the last, and keeps focus enabled', async () => {
    const p = await page();
    fakeTimers();
    const el = p.q('speed-slider');
    for (const v of ['95', '100', '105']) {
      fire(el, 'keydown');
      fire(el, 'input', v);
      fire(el, 'change');
      vi.advanceTimersByTime(100);
      expect(el.disabled).toBe(false);
    }
    expect(count(p.s)).toBe(0);
    vi.advanceTimersByTime(400);
    expect(count(p.s)).toBe(1);
    expect(p.s.last('factors.set').params).toEqual({ speed: 105 });
    // A press while the request is pending waits for the answer.
    fire(el, 'keydown');
    fire(el, 'input', '110');
    fire(el, 'change');
    vi.advanceTimersByTime(400);
    expect(count(p.s)).toBe(1);
    expect(el.disabled).toBe(false);
    p.s.push({ id: p.s.last('factors.set').id, result: fixture.results['factors.set'] });
    await tick();
    await tick();
    expect(count(p.s)).toBe(2);
    expect(p.s.last('factors.set').params).toEqual({ speed: 110 });
  });

  it('marks a value outside the slider range and sends nothing by itself', async () => {
    const p = await page();
    fakeTimers();
    p.s.push(delta({ factors: { speed: 500 } }));
    flushSync();
    expect(p.text('speed-value')).toBe('500 %');
    expect(p.q('speed-slider').value).toBe('300');
    expect(p.text('speed-outside')).toMatch(/outside 10\.\.300/);
    expect(p.q('speed-slider').getAttribute('aria-valuetext')).toMatch(/500 %.*outside/);
    vi.advanceTimersByTime(2000);
    expect(count(p.s)).toBe(0);
    // Only a move by the user sends.
    fire(p.q('speed-slider'), 'input', '295');
    fire(p.q('speed-slider'), 'change');
    vi.advanceTimersByTime(400);
    expect(p.s.last('factors.set').params).toEqual({ speed: 295 });
  });

  it('gives a screen reader the percent', async () => {
    const p = await page();
    expect(p.q('flow-slider').getAttribute('aria-valuetext')).toBe('105 %');
  });

  it('puts the slider back after a refusal', async () => {
    const p = await page();
    p.q('flow-slider').dispatchEvent(new Event('pointerdown', { bubbles: true }));
    fire(p.q('flow-slider'), 'input', '300');
    fire(p.q('flow-slider'), 'change');
    p.s.push({ id: p.s.last('factors.set').id, error: { code: 'state', message: 'no', summary: null } });
    await tick();
    await tick();
    flushSync();
    expect(p.q('flow-slider').value).toBe('105');
    expect(`${p.view.failure?.method}: ${p.view.failure?.message}`).toMatch(/factors.set: state/);
  });

  it('is disabled when the state does not enable it', async () => {
    const p = await page(false);
    expect(p.q('speed-slider').disabled).toBe(true);
    expect(p.q('flow-slider').disabled).toBe(true);
  });
});
