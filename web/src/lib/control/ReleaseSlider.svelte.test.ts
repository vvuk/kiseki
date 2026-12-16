// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The shared release slider's touch lock (the settings) and its target
// fixed at the press: locked, the slider takes no input and says why;
// the lock button opens it, it locks again 5 s after the end of its
// last use, however it ended (not while held); "never" has no lock; "on a touch screen"
// follows the pointer. A send replaced while the user holds the slider
// (the part fan changing) is not the one used for that drag.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import ReleaseSlider from './ReleaseSlider.svelte';
import { prefs, SLIDER_RELOCK_MS } from '../shell/prefs.svelte';

const mounted: object[] = [];
beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] }));
afterEach(() => {
  vi.useRealTimers();
  for (const c of mounted.splice(0)) void unmount(c);
  document.body.innerHTML = '';
  prefs.setSliderLock('auto');
});

function rig(mode: 'on' | 'off' | 'auto') {
  prefs.setSliderLock(mode);
  const a: number[] = [];
  const b: number[] = [];
  const sendA = (v: number) => (a.push(v), Promise.resolve({}));
  const sendB = (v: number) => (b.push(v), Promise.resolve({}));
  const props = $state({ value: 10, min: 0, max: 100, step: 1, send: sendA, label: 'Speed', testid: 's', disabled: false });
  const target = document.createElement('div');
  document.body.appendChild(target);
  mounted.push(mount(ReleaseSlider, { target, props }));
  flushSync();
  const input = () => target.querySelector<HTMLInputElement>('[data-testid="s"]')!;
  const lock = () => target.querySelector<HTMLButtonElement>('[data-testid="s-lock"]');
  const fire = (type: string, value?: string) => {
    if (value !== undefined) input().value = value;
    input().dispatchEvent(new Event(type, { bubbles: true }));
    flushSync();
  };
  const drag = (to: number) => {
    fire('pointerdown');
    fire('input', String(to));
    fire('change');
  };
  return { props, a, b, sendB, input, lock, fire, drag };
}
const flush = () => vi.advanceTimersByTimeAsync(0);

describe('touch slider lock', () => {
  it('locked: disabled, pointing at the lock; nothing is sent', async () => {
    const r = rig('on');
    expect(r.input().disabled).toBe(true);
    expect(r.input().dataset.locked).toBe('true');
    expect(r.input().getAttribute('aria-describedby')).toBe(r.lock()!.id);
    expect(r.lock()!.getAttribute('aria-label')).toBe('Unlock Speed');
    expect(r.lock()!.getAttribute('aria-pressed')).toBe('false');
    r.drag(50);
    await flush();
    expect(r.a).toEqual([]);
  });

  it('the relock time is 5 s, as the docs say', () => {
    expect(SLIDER_RELOCK_MS).toBe(5000);
  });

  it('unlocked by its button; locks again 5 s after the last use, not while held', async () => {
    const r = rig('on');
    r.lock()!.click();
    flushSync();
    expect(r.input().disabled).toBe(false);
    expect(r.lock()!.getAttribute('aria-pressed')).toBe('true');
    r.fire('pointerdown');
    // Held past the countdown: still open.
    await vi.advanceTimersByTimeAsync(6000);
    expect(r.input().disabled).toBe(false);
    r.fire('input', '40');
    r.fire('pointerup');
    r.fire('change');
    await flush();
    expect(r.a).toEqual([40]);
    await vi.advanceTimersByTimeAsync(4990);
    expect(r.input().disabled).toBe(false);
    await vi.advanceTimersByTimeAsync(20);
    flushSync();
    expect(r.input().disabled).toBe(true);
  });

  it('unlocked and untouched: locks again 5 s after the unlock', async () => {
    const r = rig('on');
    r.lock()!.click();
    flushSync();
    await vi.advanceTimersByTimeAsync(4990);
    expect(r.input().disabled).toBe(false);
    await vi.advanceTimersByTimeAsync(20);
    flushSync();
    expect(r.input().disabled).toBe(true);
  });

  // Every way a touch can end without a `change` starts the countdown
  // (review finding 2: a tap with no change left it open for good).
  const ends: [string, (r: ReturnType<typeof rig>) => void][] = [
    ['a tap with no change', (r) => r.fire('pointerup')],
    ['a touch that became a scroll', (r) => r.fire('pointercancel')],
    ['a release elsewhere', () => document.body.dispatchEvent(new Event('pointerup', { bubbles: true }))],
    ['lost pointer capture', (r) => r.fire('lostpointercapture')],
  ];
  for (const [what, end] of ends) {
    it(`${what}: locks again 5 s later`, async () => {
      const r = rig('on');
      r.lock()!.click();
      flushSync();
      await vi.advanceTimersByTimeAsync(3000);
      r.fire('pointerdown');
      await vi.advanceTimersByTimeAsync(10_000);
      expect(r.input().disabled).toBe(false);
      end(r);
      flushSync();
      await vi.advanceTimersByTimeAsync(4990);
      expect(r.input().disabled, what).toBe(false);
      await vi.advanceTimersByTimeAsync(20);
      flushSync();
      expect(r.input().disabled, what).toBe(true);
      expect(r.a).toEqual([]);
    });
  }

  it('the focus leaving after a key press: locks again 5 s later', async () => {
    const r = rig('on');
    r.lock()!.click();
    flushSync();
    r.input().focus();
    await vi.advanceTimersByTimeAsync(4000);
    r.fire('keydown');
    await vi.advanceTimersByTimeAsync(4000);
    expect(r.input().disabled).toBe(false);
    r.input().blur();
    flushSync();
    await vi.advanceTimersByTimeAsync(4990);
    expect(r.input().disabled).toBe(false);
    await vi.advanceTimersByTimeAsync(20);
    flushSync();
    expect(r.input().disabled).toBe(true);
  });

  it('a hidden tab locks at once, even while held', async () => {
    const r = rig('on');
    r.lock()!.click();
    flushSync();
    r.fire('pointerdown');
    const vis = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    document.dispatchEvent(new Event('visibilitychange'));
    flushSync();
    vis.mockRestore();
    expect(r.input().disabled).toBe(true);
  });

  it('locked: a press on the input or a drag from the lock button sends nothing and does not hold it open', async () => {
    const r = rig('on');
    r.fire('pointerdown');
    r.fire('input', '70');
    r.fire('change');
    r.lock()!.dispatchEvent(new Event('pointerdown', { bubbles: true }));
    r.fire('input', '80');
    r.fire('change');
    await flush();
    expect(r.a).toEqual([]);
    expect(r.input().disabled).toBe(true);
    // Unlocked by the tap afterwards, the old press holds nothing open.
    r.lock()!.click();
    flushSync();
    await vi.advanceTimersByTimeAsync(5010);
    flushSync();
    expect(r.input().disabled).toBe(true);
  });

  it('never: no lock button, the slider works at once', async () => {
    const r = rig('off');
    expect(r.lock()).toBeNull();
    r.drag(30);
    await flush();
    expect(r.a).toEqual([30]);
  });

  it('on a touch screen: locked only with a coarse pointer', () => {
    prefs.coarse = false;
    const r = rig('auto');
    expect(r.lock()).toBeNull();
    prefs.coarse = true;
    flushSync();
    expect(r.input().disabled).toBe(true);
    prefs.coarse = false;
  });

  it('the lock button follows the disabled state', () => {
    const r = rig('on');
    r.props.disabled = true;
    flushSync();
    expect(r.lock()!.disabled).toBe(true);
    // Disabled for its own reason: the reason, not the lock, describes it.
    expect(r.input().getAttribute('aria-describedby')).toBeNull();
  });
});

describe('send fixed at the press', () => {
  it('a send replaced during the drag is used from the next press on', async () => {
    const r = rig('off');
    r.fire('pointerdown');
    r.fire('input', '60');
    r.props.send = r.sendB;
    flushSync();
    r.fire('change');
    await flush();
    expect(r.a).toEqual([60]);
    expect(r.b).toEqual([]);
    r.drag(20);
    await flush();
    expect(r.b).toEqual([20]);
    expect(r.a).toEqual([60]);
  });
});
