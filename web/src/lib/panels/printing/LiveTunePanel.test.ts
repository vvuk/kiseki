// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// Live tune: the Z offset steps, the speed and flow sliders (sent on
// release only; the number shows the dragged value while held, then the
// object's; one request at a time; put back after a refusal), the part
// fan, and the advanced view's lines through the console with their
// reasons during a job. The sliders' tests came from the stage 1
// FactorControls.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import fixture from '../../api/fixture.json';
import { ALL, delta } from '../../api/objects-testkit';
import { cleanup, panel, type } from './testkit.svelte';
import { tuneMemory } from './tune.svelte';

afterEach(() => {
  vi.useRealTimers();
  cleanup();
  tuneMemory.pa = null;
  tuneMemory.paReport = null;
});
// Microtasks only: the fake timers below do not stop them.
const tick = () => new Promise<void>((r) => queueMicrotask(r));
const fakeTimers = () => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
const fire = (el: Element | null, t: string, value?: string) => {
  if (!el) throw new Error('no element');
  if (value !== undefined) (el as HTMLInputElement).value = value;
  el.dispatchEvent(new Event(t, { bubbles: true }));
  flushSync();
};
const idle = { daemon: { ...ALL.daemon, summary: 'idle', queue_running: null } };
const printing = { daemon: { ...ALL.daemon, summary: 'printing' } };
const handFan = { 'fans.part': { ...ALL['fans.part'], rule: null, duty: 0.8 } };

describe('Live tune: basic', () => {
  it('shows the offset, the factors and the part fan from the objects', async () => {
    const p = await panel('livetune', idle);
    expect(p.text('z-offset')).toBe('+0.050mm');
    expect(p.text('speed-value')).toBe('90%');
    expect(p.text('flow-value')).toBe('105%');
    expect(p.q<HTMLInputElement>('speed-slider')!.value).toBe('90');
    // The fixture's part fan is set by its rule: no slider.
    expect(p.text('fan-rule')).toContain('with-motors');
    expect(p.q('fan-slider')).toBeNull();
  });

  it('renders with every object absent and before any snapshot', async () => {
    for (const view of ['basic', 'advanced'] as const) {
      const p = await panel('livetune', {}, view, false);
      expect(p.q<HTMLInputElement>('speed-slider')!.disabled).toBe(true);
      const q = await panel('livetune', { factors: null, gcode_offset: null, toolhead: null, 'fans.part': null, motion: null, config: null, shaper: null }, view);
      expect(q.text('z-offset')).toBe('–mm');
    }
  });

  it('offers Z offset steps of 0.01, 0.05, 0.10 and 0.25 mm each way', async () => {
    const p = await panel('livetune', printing);
    const steps = [...p.target.querySelectorAll<HTMLButtonElement>('.steps button')].map((b) => [b.dataset.testid, b.textContent?.trim()]);
    expect(steps).toEqual([
      ['z--0.01', '−0.01'],
      ['z--0.05', '−0.05'],
      ['z--0.1', '−0.10'],
      ['z--0.25', '−0.25'],
      ['z-0.01', '+0.01'],
      ['z-0.05', '+0.05'],
      ['z-0.1', '+0.10'],
      ['z-0.25', '+0.25'],
    ]);
    p.click(p.q('z--0.25'));
    expect(p.actions()).toEqual([{ method: 'gcode_offset.adjust', params: { z: -0.25 } }]);
    // The other steps wait for its answer.
    expect(p.q<HTMLButtonElement>('z-0.1')!.disabled).toBe(true);
    p.s.push({ id: p.sent('gcode_offset.adjust')[0].id, result: fixture.results['gcode_offset.adjust'] });
    await p.flush();
    p.click(p.q('z-0.1'));
    expect(p.sent('gcode_offset.adjust').map((r) => r.params)).toEqual([{ z: -0.25 }, { z: 0.1 }]);
  });

  it('steps the Z offset, one request per click, also while printing', async () => {
    const p = await panel('livetune', printing);
    p.click(p.q('z--0.01'));
    expect(p.actions()).toEqual([{ method: 'gcode_offset.adjust', params: { z: -0.01 } }]);
    // While it is in flight the steps wait (no queue of steps).
    expect(p.q<HTMLButtonElement>('z-0.05')!.disabled).toBe(true);
    p.s.push({ id: p.sent('gcode_offset.adjust')[0].id, result: fixture.results['gcode_offset.adjust'] });
    await p.flush();
    p.click(p.q('z-0.05'));
    expect(p.sent('gcode_offset.adjust').map((r) => r.params)).toEqual([{ z: -0.01 }, { z: 0.05 }]);
  });

  it('sends a slider on release only and shows the dragged value meanwhile', async () => {
    const p = await panel('livetune', printing);
    const el = p.q<HTMLInputElement>('speed-slider')!;
    fire(el, 'pointerdown');
    for (const v of ['95', '100', '110']) fire(el, 'input', v);
    expect(p.sent('factors.set')).toHaveLength(0);
    expect(p.text('speed-value')).toBe('110%');
    expect(p.q('speed-value')!.classList.contains('held')).toBe(true);
    fire(el, 'change');
    expect(p.actions()).toEqual([{ method: 'factors.set', params: { speed: 110 } }]);
    p.s.push({ id: p.sent('factors.set')[0].id, result: fixture.results['factors.set'] });
    p.s.push(delta({ factors: { speed: 110 } }));
    await tick();
    await tick();
    flushSync();
    // Read back from the object.
    expect(p.text('speed-value')).toBe('110%');
    expect(p.q('speed-value')!.classList.contains('held')).toBe(false);
  });

  it('keeps the thumb where the user dragged it when a delta arrives', async () => {
    const p = await panel('livetune', idle);
    const el = p.q<HTMLInputElement>('speed-slider')!;
    fire(el, 'pointerdown');
    fire(el, 'input', '150');
    p.s.push(delta({ factors: { speed: 120 } }));
    flushSync();
    expect(el.value).toBe('150');
    fire(el, 'change');
    expect(p.sent('factors.set').at(-1)!.params).toEqual({ speed: 150 });
    p.s.push({ id: p.sent('factors.set').at(-1)!.id, result: fixture.results['factors.set'] });
    await tick();
    await tick();
    flushSync();
    p.s.push(delta({ factors: { speed: 130 } }));
    flushSync();
    expect(el.value).toBe('130');
  });

  it('sends a run of arrow presses once, after the last; one request at a time', async () => {
    const p = await panel('livetune', idle);
    fakeTimers();
    const el = p.q<HTMLInputElement>('flow-slider')!;
    for (const v of ['100', '95', '90']) {
      fire(el, 'keydown');
      fire(el, 'input', v);
      fire(el, 'change');
      vi.advanceTimersByTime(100);
      expect(el.disabled).toBe(false);
    }
    expect(p.sent('factors.set')).toHaveLength(0);
    vi.advanceTimersByTime(400);
    expect(p.sent('factors.set').map((r) => r.params)).toEqual([{ flow: 90 }]);
    fire(el, 'keydown');
    fire(el, 'input', '85');
    fire(el, 'change');
    vi.advanceTimersByTime(400);
    expect(p.sent('factors.set')).toHaveLength(1);
    p.s.push({ id: p.sent('factors.set')[0].id, result: fixture.results['factors.set'] });
    await tick();
    await tick();
    expect(p.sent('factors.set').map((r) => r.params)).toEqual([{ flow: 90 }, { flow: 85 }]);
  });

  it('marks a value outside the slider range and sends nothing by itself', async () => {
    const p = await panel('livetune', idle);
    fakeTimers();
    p.s.push(delta({ factors: { speed: 500 } }));
    flushSync();
    expect(p.text('speed-value')).toBe('500%');
    // The slider is widened to the value in force: its thumb shows it.
    expect(p.q<HTMLInputElement>('speed-slider')!.value).toBe('500');
    expect(p.q<HTMLInputElement>('speed-slider')!.max).toBe('500');
    expect(p.text('speed-outside')).toMatch(/outside the usual 10\.\.300 % \(set by a line\): the slider runs 10\.\.500 %/);
    expect(p.q('speed-slider')!.getAttribute('aria-valuetext')).toBe('500 %');
    vi.advanceTimersByTime(2000);
    expect(p.sent('factors.set')).toHaveLength(0);
  });

  it('puts the slider back after a refusal', async () => {
    const p = await panel('livetune', idle);
    const el = p.q<HTMLInputElement>('flow-slider')!;
    fire(el, 'pointerdown');
    fire(el, 'input', '300');
    fire(el, 'change');
    p.s.push({ id: p.sent('factors.set')[0].id, error: { code: 'state', message: 'no', summary: null } });
    await tick();
    await tick();
    flushSync();
    expect(el.value).toBe('105');
    expect(p.text('flow-value')).toBe('105%');
  });

  it('is disabled with the reason when the state does not enable it', async () => {
    const p = await panel('livetune', { daemon: { ...ALL.daemon, summary: 'faulted' }, ...handFan });
    expect(p.q<HTMLInputElement>('speed-slider')!.disabled).toBe(true);
    expect(p.q<HTMLInputElement>('fan-slider')!.disabled).toBe(true);
    // The offset is taken in every state.
    expect(p.q<HTMLButtonElement>('z-0.01')!.disabled).toBe(false);
  });

  it('sets the part fan on release', async () => {
    const p = await panel('livetune', { ...printing, ...handFan });
    expect(p.text('fan-value')).toBe('80%');
    const el = p.q<HTMLInputElement>('fan-slider')!;
    fire(el, 'pointerdown');
    fire(el, 'input', '40');
    expect(p.text('fan-value')).toBe('40%');
    fire(el, 'change');
    expect(p.actions()).toEqual([{ method: 'fan.set', params: { fan: 'part', duty: 0.4 } }]);
  });
});

describe('Live tune: advanced', () => {
  it('sets pressure advance through the console and says it was set from this page', async () => {
    const p = await panel('livetune', idle, 'advanced');
    expect(p.text('pa-last')).toMatch(/not served/);
    type(p.q<HTMLInputElement>('pa'), '0.042');
    type(p.q<HTMLInputElement>('smooth'), '0.02');
    p.click(p.q('pa-set'));
    expect(p.actions()).toEqual([{ method: 'gcode.run', params: { line: 'SET_PRESSURE_ADVANCE ADVANCE=0.042 SMOOTH_TIME=0.02' } }]);
    p.s.push({ id: p.sent('gcode.run')[0].id, result: { output: [], machine: 'ready' } });
    await p.flush();
    await p.flush();
    expect(p.text('pa-last')).toMatch(/Set from this page at .*: 0\.042 s, smooth 0\.02 s \(a macro or another client may have changed it since; Ask shows the value in force\)/);
    // Ask the daemon: a bare SET_PRESSURE_ADVANCE, its answer shown.
    p.click(p.q('pa-ask'));
    expect(p.sent('gcode.run').at(-1)!.params).toEqual({ line: 'SET_PRESSURE_ADVANCE' });
    p.s.push({ id: p.sent('gcode.run').at(-1)!.id, result: { output: ['pressure_advance: 0.042000', 'smooth_time: 0.020000'], machine: 'ready' } });
    await p.flush();
    await p.flush();
    expect(p.text('pa-report')).toContain('pressure_advance: 0.042000');
  });

  it('sets the limits and goes back to the config\'s values', async () => {
    const p = await panel('livetune', idle, 'advanced');
    type(p.q<HTMLInputElement>('acc'), '2000');
    p.click(p.q('limits-set'));
    expect(p.actions()).toEqual([{ method: 'gcode.run', params: { line: 'SET_VELOCITY_LIMIT ACCEL=2000' } }]);
    p.s.push({ id: p.sent('gcode.run')[0].id, result: { output: [], machine: 'ready' } });
    await p.flush();
    await p.flush();
    // In force 200 mm/s (motion) under the config's 300: not the config's.
    p.click(p.q('limits-config'));
    expect(p.sent('gcode.run').at(-1)!.params).toEqual({ line: 'SET_VELOCITY_LIMIT VELOCITY=300 ACCEL=3000 SQUARE_CORNER_VELOCITY=5' });
    expect(p.sent('gcode.run')).toHaveLength(2);
    p.s.push({ id: p.sent('gcode.run').at(-1)!.id, result: { output: [], machine: 'ready' } });
    p.s.push(delta({ motion: { velocity: 300 } }));
    await p.flush();
    await p.flush();
    expect(p.q<HTMLButtonElement>('limits-config')!.disabled).toBe(true);
  });

  it('disables the console lines during a job, with the reason; the offset stays', async () => {
    const p = await panel('livetune', printing, 'advanced');
    for (const id of ['pa', 'smooth', 'vel', 'acc', 'scv', 'pa-set', 'pa-ask', 'limits-set', 'limits-config']) {
      const el = p.q<HTMLInputElement>(id)!;
      expect(el.disabled, id).toBe(true);
      expect(el.title, id).toBe('Unavailable while a job is running.');
    }
    p.click(p.q('z-reset'));
    expect(p.actions()).toEqual([{ method: 'gcode_offset.set', params: { z: 0 } }]);
    p.s.push({ id: p.sent('gcode_offset.set')[0].id, result: fixture.results['gcode_offset.set'] });
    await p.flush();
    type(p.target.querySelector<HTMLInputElement>('input[aria-label="X offset, mm"]'), '0.1');
    p.click(p.q('xy-set'));
    expect(p.sent('gcode_offset.set').at(-1)!.params).toEqual({ x: 0.1 });
  });

  it('shows the shapers in use', async () => {
    const p = await panel('livetune', idle, 'advanced');
    expect(p.target.textContent).toContain('MZV · 52.5 Hz');
    expect(p.target.textContent).toMatch(/Shaper Y\s*none/);
  });
});

describe('Live tune: fixes of the review (K-845)', () => {
  const ok = { output: [], machine: 'ready' };
  async function setPA(p: Awaited<ReturnType<typeof panel>>) {
    type(p.q<HTMLInputElement>('pa'), '0.05');
    p.click(p.q('pa-set'));
    p.s.push({ id: p.sent('gcode.run').at(-1)!.id, result: ok });
    await p.flush();
    await p.flush();
    expect(p.text('pa-last')).toMatch(/Set from this page/);
  }

  it('forgets the pressure advance set from this page on a new connection (reconnect, restart)', async () => {
    const p = await panel('livetune', idle, 'advanced');
    await setPA(p);
    p.app.hello = { ...p.app.hello! };
    await p.flush();
    expect(p.text('pa-last')).toBe('The value in force is not served: Ask shows it.');
    expect(tuneMemory.pa).toBeNull();
  });

  it('forgets it when a job starts', async () => {
    const p = await panel('livetune', idle, 'advanced');
    await setPA(p);
    p.s.push(delta({ job: { state: 'running' } }));
    await p.flush();
    expect(tuneMemory.pa).toBeNull();
  });

  it('forgets it, and the Ask answer, on a config reload (new generation)', () => {
    const ctx = { hello: {}, generation: 3, job: 'none' };
    tuneMemory.pa = { advance: 0.05, smooth: null, at: 0, ctx };
    tuneMemory.paReport = { lines: [], at: 0, ctx };
    tuneMemory.check(ctx);
    expect(tuneMemory.pa).not.toBeNull();
    tuneMemory.check({ ...ctx, generation: 4 });
    expect(tuneMemory.pa).toBeNull();
    expect(tuneMemory.paReport).toBeNull();
  });

  it('sets X and Y, each in its own key', async () => {
    const p = await panel('livetune', idle, 'advanced');
    type(p.q<HTMLInputElement>('off-x'), '1.5');
    type(p.q<HTMLInputElement>('off-y'), '-2');
    p.click(p.q('xy-set'));
    expect(p.actions()).toEqual([{ method: 'gcode_offset.set', params: { x: 1.5, y: -2 } }]);
  });

  for (const [field, raw, btn, msg] of [
    ['off-x', '0x10', 'xy-set', /X offset: "0x10" is not a plain number/],
    ['off-y', '101', 'xy-set', /Y offset: 101 is outside -100 to 100 mm/],
    ['pa', '1e-7', 'pa-set', /not a plain number/],
    ['pa', '0,05', 'pa-set', /use a point/],
    ['pa', '-0.1', 'pa-set', /no minus sign/],
    ['smooth', '0.6', 'pa-set', /Smooth time: 0\.6 is outside 0 to 0\.5 s/],
    ['vel', '0', 'limits-set', /Speed: 0 is outside above 0/],
    ['vel', '1000000', 'limits-set', /Speed: 1000000 is outside above 0 up to \d+ mm\/s/],
    ['acc', 'fast', 'limits-set', /not a plain number/],
  ] as const) {
    it(`refuses ${field} ${JSON.stringify(raw)}: Set disabled, the reason shown, nothing sent`, async () => {
      const p = await panel('livetune', idle, 'advanced');
      type(p.q<HTMLInputElement>(field), raw);
      expect(p.q<HTMLButtonElement>(btn)!.disabled).toBe(true);
      expect(p.q(field)!.getAttribute('aria-invalid')).toBe('true');
      expect(p.target.querySelector('.fielderr')!.textContent).toMatch(msg);
      expect(p.q(btn)!.getAttribute('aria-describedby')).toBe(p.target.querySelector('.fielderr')!.id);
      p.click(p.q(btn));
      expect(p.actions()).toEqual([]);
    });
  }

  it('steps one step from a value above the usual range, never down to its end', async () => {
    const p = await panel('livetune', idle);
    fakeTimers();
    p.s.push(delta({ factors: { speed: 500 } }));
    flushSync();
    const el = p.q<HTMLInputElement>('speed-slider')!;
    el.stepDown();
    expect(el.value).toBe('495');
    fire(el, 'input');
    fire(el, 'change');
    vi.advanceTimersByTime(1000);
    expect(p.sent('factors.set').map((r) => r.params)).toEqual([{ speed: 495 }]);
  });

  it('steps by 1 % from a value off the 5 % grid, and stops at the ends', async () => {
    const p = await panel('livetune', idle);
    p.s.push(delta({ factors: { speed: 103, flow: 300 } }));
    flushSync();
    const sp = p.q<HTMLInputElement>('speed-slider')!;
    expect([sp.value, sp.step, sp.min, sp.max]).toEqual(['103', '1', '10', '300']);
    sp.stepDown();
    expect(sp.value).toBe('102');
    const fl = p.q<HTMLInputElement>('flow-slider')!;
    expect([fl.value, fl.step, fl.max]).toEqual(['300', '5', '300']);
    fl.stepUp();
    expect(fl.value).toBe('300');
  });

  it('shows why its controls are locked as lines', async () => {
    const p = await panel('livetune', printing, 'advanced');
    expect(p.q('tune-lock')).toBeNull();
    expect(p.text('line-lock')).toBe('Unavailable while a job is running.');
    expect(p.q('line-lock')!.className).toBe('sr-only');
    expect(p.q('pa-set')!.getAttribute('aria-describedby')).toBe(p.q('line-lock')!.id);
    cleanup();
    const q = await panel('livetune', {}, 'basic', false);
    expect(q.text('tune-lock')).toMatch(/^Locked: State not live/);
    expect(q.q('z--0.05')!.getAttribute('aria-describedby')).toBe(q.q('tune-lock')!.id);
  });
});
