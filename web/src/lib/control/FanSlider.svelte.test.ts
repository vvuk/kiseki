// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The control page's fan slider (K-821): the factor sliders' release rule
// (ReleaseSlider), a fan set by its config rule shows the rule instead.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import fixture from '../api/fixture.json';
import { ApiClient } from '../api/client';
import { ALL, delta, serve } from '../api/objects-testkit';
import { FakeSocket } from '../calibration/testkit';
import type { FanObj } from '../api/types';
import FanSlider from './FanSlider.svelte';
import { ControlView } from './view.svelte';

const tick = () => new Promise<void>((r) => queueMicrotask(r));
const fakeTimers = () => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
const mounted: { c: object; view: ControlView }[] = [];
afterEach(() => {
  vi.useRealTimers();
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.view.stop();
  }
  document.body.innerHTML = '';
});

const BASE = ALL['fans.part'] as unknown as FanObj;

/** The fan slider of `fans.part` as the page uses it: the fan object from
 *  the store, re-read on every delta. `rule` null: set by hand. */
async function page(over: Partial<FanObj> = {}, enabled = true) {
  const s = new FakeSocket();
  const view = new ControlView((h) => new ApiClient(h, 'ws://test/api/ws', () => s));
  view.start();
  s.onopen?.();
  s.push(fixture.hello);
  await serve(s, { 'fans.part': { ...BASE, rule: null, ...over } as never });
  const target = document.createElement('div');
  document.body.appendChild(target);
  const props = $state({ view, name: 'part', fan: view.objs.get<FanObj>('fans.part')!, enabled });
  const c = mount(FanSlider, { target, props });
  mounted.push({ c, view });
  flushSync();
  const q = () => target.querySelector<HTMLInputElement>('[data-testid="fan-part-slider"]')!;
  // A delta: the page passes the new fan object down.
  const push = (changed: Partial<FanObj>) => {
    s.push(delta({ 'fans.part': changed as never }));
    props.fan = view.objs.get<FanObj>('fans.part')!;
    flushSync();
  };
  return { s, view, q, push, target };
}
const fire = (el: Element, type: string, value?: string) => {
  if (value !== undefined) (el as HTMLInputElement).value = value;
  el.dispatchEvent(new Event(type, { bubbles: true }));
  flushSync();
};
const count = (s: FakeSocket) => s.sent.filter((m) => m.method === 'fan.set').length;
const answer = async (s: FakeSocket) => {
  s.push({ id: s.last('fan.set').id, result: fixture.results['fan.set'] });
  await tick();
  await tick();
  flushSync();
};

describe('fan slider', () => {
  it('shows the duty and follows a delta', async () => {
    const p = await page();
    expect(p.q().value).toBe('50');
    expect(p.q().getAttribute('aria-valuetext')).toBe('50 %');
    p.push({ duty: 0.8 });
    expect(p.q().value).toBe('80');
  });

  it('sends nothing while dragging and one request on release', async () => {
    const p = await page();
    p.q().dispatchEvent(new Event('pointerdown', { bubbles: true }));
    for (const v of ['55', '60', '75']) fire(p.q(), 'input', v);
    expect(count(p.s)).toBe(0);
    fire(p.q(), 'change');
    expect(count(p.s)).toBe(1);
    expect(p.s.last('fan.set').params).toEqual({ fan: 'part', duty: 0.75 });
    // Not disabled while pending (the keyboard keeps its focus).
    expect(p.q().disabled).toBe(false);
  });

  it('keeps the thumb where the user dragged it when a delta arrives', async () => {
    const p = await page();
    p.q().dispatchEvent(new Event('pointerdown', { bubbles: true }));
    fire(p.q(), 'input', '90');
    p.push({ duty: 0.3 });
    expect(p.q().value).toBe('90');
    fire(p.q(), 'change');
    expect(p.s.last('fan.set').params).toEqual({ fan: 'part', duty: 0.9 });
    // Answered: the thumb follows the object again.
    await answer(p.s);
    p.push({ duty: 0.9 });
    expect(p.q().value).toBe('90');
    p.push({ duty: 0.2 });
    expect(p.q().value).toBe('20');
  });

  it('sends a run of arrow presses once, after the last', async () => {
    const p = await page();
    fakeTimers();
    const el = p.q();
    for (const v of ['55', '60', '65']) {
      fire(el, 'keydown');
      fire(el, 'input', v);
      fire(el, 'change');
      vi.advanceTimersByTime(100);
      expect(el.disabled).toBe(false);
    }
    expect(count(p.s)).toBe(0);
    vi.advanceTimersByTime(400);
    expect(count(p.s)).toBe(1);
    expect(p.s.last('fan.set').params).toEqual({ fan: 'part', duty: 0.65 });
    // A press while the request is pending waits for the answer.
    fire(el, 'keydown');
    fire(el, 'input', '70');
    fire(el, 'change');
    vi.advanceTimersByTime(400);
    expect(count(p.s)).toBe(1);
    await answer(p.s);
    expect(count(p.s)).toBe(2);
    expect(p.s.last('fan.set').params).toEqual({ fan: 'part', duty: 0.7 });
  });

  it('puts the slider back after a refusal', async () => {
    const p = await page();
    p.q().dispatchEvent(new Event('pointerdown', { bubbles: true }));
    fire(p.q(), 'input', '100');
    fire(p.q(), 'change');
    p.s.push({ id: p.s.last('fan.set').id, error: { code: 'refused', message: 'no', summary: null } });
    await tick();
    await tick();
    flushSync();
    expect(p.q().value).toBe('50');
    expect(p.view.failure).toMatch(/fan.set: refused/);
  });

  it('shows a held fan at the duty it runs at', async () => {
    const p = await page({ forced: true, duty: 1, set_duty: 0.2 });
    expect(p.q().value).toBe('100');
  });

  it('has no slider for a fan set by its config rule', async () => {
    const p = await page({ rule: 'with-motors' });
    expect(p.target.querySelector('[data-testid="fan-part-slider"]')).toBeNull();
    expect(p.target.querySelector('[data-testid="fan-part-rule"]')!.textContent).toBe('with-motors');
  });

  it('is disabled when the state does not enable it', async () => {
    const p = await page({}, false);
    expect(p.q().disabled).toBe(true);
  });
});
