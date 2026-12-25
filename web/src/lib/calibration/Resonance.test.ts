// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The resonance section's markup against recorded exchanges: what is shown
// in each state, which buttons exist and are disabled, and that the table
// and the plot carry the result's own numbers.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';

// uPlot draws on a canvas jsdom does not have: record what it is given.
const plots = vi.hoisted(() => [] as { opts: { series: { label?: string }[] }; data: (number | null)[][] }[]);
vi.mock('uplot', () => ({
  default: class {
    constructor(opts: never, data: never) {
      plots.push({ opts, data });
    }
    destroy() {}
    setSize() {}
  },
}));

import { askGuard } from '../control/AskLine.svelte';
import Resonance from './Resonance.svelte';
import type { ResonanceView } from './resonance-view.svelte';
import type { ResonanceLastResult, ResonanceResult } from '../api/types';
import { pctText } from './resonance-view.svelte';
import { ESTIMATE, checked, configured, delta, estimated, events, flagged, lastWith, measuring, refusal, replay, result, reconnect, rig, serve, state, tick, unresolved } from './resonance-kit';

// What a press sends is tested without the guard time (`Steps.svelte`).
askGuard.ms = 0;

const mounted: { c: object; view: ResonanceView }[] = [];
async function page(r: Awaited<ReturnType<typeof rig>>) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(Resonance, { target, props: { view: r.view } });
  mounted.push({ c, view: r.view });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const b = (id: string) => target.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`);
  const text = () => target.textContent ?? '';
  const step = () => target.querySelector('[data-testid="step-title"]')!.textContent!;
  const axis = (x: 'x' | 'y') => (b(`axis-${x}`)!.click(), flushSync());
  return { target, q, b, text, step, axis, ...r };
}
afterEach(() => {
  for (const m of mounted.splice(0)) {
    void unmount(m.c);
    m.view.stop();
  }
  document.body.innerHTML = '';
  plots.length = 0;
});

describe('what the config allows (capabilities)', () => {
  const NO_Y = { available: false, reason: 'no accelerometer measures Y: name one in resonance-test' };

  it('an axis the config cannot measure: the reason, Check and Measure disabled, the other axis as before', async () => {
    const o = state();
    const p = await page(await rig({ ...o, capabilities: { ...(o.capabilities as object), resonance_y: NO_Y } as never }));
    expect(p.q('unavailable-x')).toBeNull();
    expect(p.b('check-x')!.disabled).toBe(false);
    expect(p.b('axis-y')!.textContent).toContain('cannot be measured');
    p.axis('y');
    expect(p.q('unavailable-y')!.textContent).toContain(NO_Y.reason);
    expect(p.b('check-y')!.disabled).toBe(true);
    expect(p.b('measure-y')).toBeNull();
    await p.view.check('y');
    expect(p.s.of('resonance.check').length).toBe(0);
  });

  it('without the object, with it null or a field missing: both axes are offered', async () => {
    const o = state();
    for (const c of [null, { resonance_x: null, resonance_y: null }, { probe: null }]) {
      const p = await page(await rig({ ...o, capabilities: c as never }));
      expect(p.q('unavailable-x')).toBeNull();
      expect(p.b('check-x')!.disabled).toBe(false);
      p.axis('y');
      expect(p.q('unavailable-y')).toBeNull();
      expect(p.b('check-y')!.disabled).toBe(false);
    }
  });
});

describe('what moves asks', () => {
  it('low over the bed: the question names the height; each press raises Z by 10 mm', async () => {
    const p = await page(await rig(state({ machine: { homed: [true, true, true], position: [10, 10, 0.2] } })));
    p.b('middle')!.click();
    flushSync();
    expect(p.q('middle-ask-text')!.textContent).toContain('The nozzle is at Z 0.20 mm');
    expect(p.q('raise-now')!.textContent).toContain('too low');
    // Above Check: they come first.
    expect(p.b('raise')!.compareDocumentPosition(p.b('check-x')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    p.b('raise')!.click();
    p.b('raise')!.click();
    expect(p.s.of('machine.jog').map((q) => q.params)).toEqual([{ z: 10 }]);
    p.s.answer('machine.jog', { output: [] });
    await tick();
    // The height changed: the question about the old one is gone.
    p.s.push(delta(state({ machine: { homed: [true, true, true], position: [10, 10, 10.2] } })));
    flushSync();
    expect(p.q('middle-ask')).toBeNull();
    expect(p.q('raise-now')!.textContent).toBe('✓ Now at Z 10.20 mm.');
    expect(p.b('raise')!.disabled).toBe(false);
  });

  it('homed axes whose position is not known: said, not called centered or not homed', async () => {
    const p = await page(await rig(state({ machine: { position: [125, null, null] as never } })));
    expect(p.q('middle-now')!.textContent).toBe('The position of Y is not known.');
    expect(p.q('raise-now')!.textContent).toBe('The height is not known.');
    expect(p.b('raise')!.disabled).toBe(true);
  });

  it("the question goes with its check, and another client's run is not taken for the last axis", async () => {
    const p = await page(await rig());
    await checked(p);
    flushSync();
    p.b('measure-x')!.click();
    flushSync();
    expect(p.q('measure-ask')).not.toBeNull();
    p.s.push({ topic: 'console', data: { seq: 900, t_s: 1, client: 9, line: 'M114', output: [], error: null, truncated: false } });
    flushSync();
    expect(p.q('measure-ask')).toBeNull();
    p.s.push(delta(measuring()));
    for (const e of events.slice(0, 3)) p.s.push({ topic: 'event', data: e });
    expect(p.view.runAxis).toBe('x');
    p.s.push(delta(state()));
    p.s.push(delta(measuring()));
    flushSync();
    expect(p.view.runAxis).toBeNull();
    expect(p.view.progress).toEqual([]);
  });
});

describe('resonance section', () => {
  it('nothing measured: check offered, measure not before a passing check', async () => {
    const p = await page(await rig());
    expect(p.step()).toBe('Step 2 of 4: Get ready and check');
    expect(p.b('axis-x')!.textContent).toContain('not measured');
    expect(p.b('check-x')!.disabled).toBe(false);
    expect(p.b('measure-x')).toBeNull();
    // The other axis is one press away, never on the page too.
    expect(p.b('check-y')).toBeNull();
    expect(p.s.of('resonance.measure').length).toBe(0);
  });

  it('a refused object subscription is said, not only "waiting"', async () => {
    const r = await rig();
    const s2 = await reconnect(r);
    const p = await page(r);
    expect(p.q('blocked')!.textContent).toBe("Waiting for the daemon's state.");
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    // The first try and its five retries.
    for (let i = 0; i < 6; i++) {
      await vi.advanceTimersByTimeAsync(60_000);
      s2.refuse('objects.list', 'refused', 'no such objects');
      await vi.advanceTimersByTimeAsync(0);
    }
    const tries = s2.of('objects.list').length;
    await vi.advanceTimersByTimeAsync(600_000);
    vi.useRealTimers();
    flushSync();
    expect(s2.of('objects.list').length).toBe(tries);
    expect(p.q('blocked')!.textContent).toContain("refused the page's object subscription:");
    expect(p.q('blocked')!.textContent).toContain('no such objects');
    expect(p.b('check-x')!.disabled).toBe(true);
  });

  it('a passing check: the figures, the cap, and what measuring will do', async () => {
    const p = await page(await rig());
    const c = p.view.check('x');
    replay(p.s, 'resonance.check', 'check-pass');
    await c;
    flushSync();
    expect(p.step()).toBe('Step 3 of 4: Measure X');
    const f = p.q('check-result-x')!.textContent!;
    expect(f).toContain('accelerometer toolhead on tool at 1600 Hz (answered, chip id 0xe5)');
    expect(f).toContain('5 to 130 Hz in 62.7 s');
    expect(f).toContain('up to 6000 mm/s²');
    expect(f).toContain('-5.01 to +0.00 mm from 150.00 (a stop at any moment included)');
    expect(f).toContain('30.5 mm/s (a stop at any moment included)');
    expect(p.text()).toContain('This check is good for 60 s');
    expect(p.q('measure-note-x')!.textContent).toContain('The toolhead will move back and forth along X for about 63 s');
    expect(p.q('measure-note-x')!.textContent).toContain('between X 145.0 and 150.0 mm');
    const m = p.b('measure-x')!;
    expect(m.disabled).toBe(false);
    m.click();
    flushSync();
    m.click();
    expect(p.s.of('resonance.measure').length).toBe(0);
    expect(p.q('measure-ask-text')!.textContent).toContain('along X for about 63 s, from 5 to 130 Hz at up to 6000 mm/s²');
    const yes = p.b('measure-ask-yes')!;
    yes.click();
    yes.click();
    flushSync();
    expect(p.s.of('resonance.measure').length).toBe(1);
    expect(p.b('measure-x')).toBeNull();
    p.axis('y');
    expect(p.b('check-y')!.disabled).toBe(true);
    expect(p.q('cap')!.textContent).toContain('at most 6000 mm/s²');
    expect(p.target.querySelector<HTMLInputElement>('[data-testid="accel"]')!.placeholder).toBe('config: 6000');
  });

  it('values typed into the fields are sent as numbers; empty fields are left out', async () => {
    const p = await page(await rig());
    const type = (id: string, v: string) => {
      const i = p.target.querySelector<HTMLInputElement>(`[data-testid="${id}"]`)!;
      i.value = v;
      i.dispatchEvent(new Event('input', { bubbles: true }));
    };
    p.axis('y');
    type('from', '20');
    type('to', '70');
    type('accel', '4000');
    type('per-hz', '150');
    type('glide', '0');
    type('glide-accel', '800');
    flushSync();
    p.b('check-y')!.click();
    expect(p.s.last('resonance.check').params).toEqual({ axis: 'y', f_min: 20, f_max: 70, max_accel: 4000, accel_per_hz: 150, glide_distance: 0, glide_accel: 800 });
    replay(p.s, 'resonance.check', 'check-narrow');
    await tick();
    p.axis('x');
    type('accel', '');
    type('per-hz', '');
    type('glide', '');
    type('glide-accel', '');
    flushSync();
    p.b('check-x')!.click();
    expect(p.s.last('resonance.check').params).toEqual({ axis: 'x', f_min: 20, f_max: 70 });
  });

  it('typing in the range fields leaves their foldout open', async () => {
    const p = await page(await rig());
    const range = () => p.target.querySelector<HTMLDetailsElement>('[data-testid="range"]')!;
    const from = p.target.querySelector<HTMLInputElement>('[data-testid="from"]')!;
    const type = async (v: string) => {
      from.value = v;
      from.dispatchEvent(new Event('input', { bubbles: true }));
      flushSync();
      await tick();
    };
    expect(range().open).toBe(false);
    range().open = true;
    await tick(); // the toggle event
    for (const v of ['5', '2', '20', '6', '']) {
      await type(v);
      expect(range().open, `after "${v}"`).toBe(true);
    }
    // Folded by the user: a good value leaves it so, a wrong one opens it.
    range().open = false;
    await tick();
    await type('6');
    expect(range().open).toBe(false);
    await type('2');
    expect(range().open).toBe(true);
  });

  it('a refused check: the message in full; no accelerometer adds where to declare one', async () => {
    const p = await page(await rig());
    const c = p.view.check('x');
    replay(p.s, 'resonance.check', 'check-no-accel');
    await c;
    flushSync();
    const e = p.q('check-error-x')!.textContent!;
    expect(e).toContain(`Refused: ${refusal('check-no-accel').message}`);
    expect(e).toContain('The printer config must declare an accelerometer');
    expect(p.b('measure-x')).toBeNull();
  });

  it('running (here): progress lines, the stop and what it leaves behind', async () => {
    const p = await page(await rig());
    await checked(p);
    void p.view.measure('x');
    p.s.push(delta(measuring()));
    for (const e of events.slice(0, 3)) p.s.push({ topic: 'event', data: e });
    flushSync();
    expect(p.q('progress')!.textContent).toBe('X: 30 Hz');
    const t = p.q('running')!.textContent!;
    expect(p.step()).toBe('Step 3 of 4: Measure X');
    expect(t).toContain('Leaving this page does not stop the measurement.');
    expect(t).toContain('If you stop it, the shaking will end within about 1.5 s, without a result, and the axis will stay where it is then.');
    expect(p.b('abort')!.disabled).toBe(false);
    expect(p.b('estop')).toBeNull();
    p.b('abort')!.click();
    expect(p.s.of('machine.abort').length).toBe(1);
  });

  it('running (elsewhere): shown, nothing can start', async () => {
    const p = await page(await rig(measuring()));
    expect(p.q('running')).not.toBeNull();
    expect(p.b('abort')!.disabled).toBe(false);
    expect(p.text()).not.toContain('another client');
    expect(p.b('check-x')).toBeNull();
    expect(p.b('measure-x')).toBeNull();
  });

  it('a run of the other axis: said with its stop, the axis shown stays', async () => {
    const p = await page(await rig());
    p.axis('y');
    p.s.push(delta(measuring()));
    for (const e of events.slice(0, 3)) p.s.push({ topic: 'event', data: e });
    flushSync();
    expect(p.step()).toContain('Get ready');
    expect(p.b('axis-x')!.textContent).toContain('measuring');
    expect(p.b('check-y')!.disabled).toBe(true);
    p.q('other-axis')!.querySelector('button')!.click();
    expect(p.s.of('machine.abort').length).toBe(1);
  });

  it('a tool opened late has the run: its axis and its lines, from the log', async () => {
    const r = await rig();
    for (const e of events.slice(0, 3)) r.s.push({ topic: 'event', data: e });
    const { ResonanceView: V } = await import('./resonance-view.svelte');
    const late = new V(r.app);
    late.start();
    await tick();
    expect(late.progress.at(-1)).toBe('X: 30 Hz');
    late.stop();
  });

  it('step 1: an axis not homed is homed here, one request; to the middle moves only what is homed', async () => {
    const p = await page(await rig(state({ machine: { homed: [false, false, false] } })));
    expect(p.step()).toBe('Step 1 of 4: Home X');
    p.b('home-x')!.click();
    p.b('home-x')!.click();
    expect(p.s.of('machine.home').map((q) => q.params)).toEqual([{ axes: ['x'] }]);
    p.s.answer('machine.home', { output: [] });
    await tick();
    p.s.push(delta(state({ machine: { homed: [true, false, false] } })));
    flushSync();
    expect(p.step()).toContain('Step 2 of 4');
    expect(p.q('middle-now')!.textContent).toBe('Now at X 10.0 mm. Y is not homed and will stay where it is.');
    expect(p.b('raise')!.disabled).toBe(true);
    expect(p.q('raise-now')!.textContent).toContain('Z is not homed');
    p.b('middle')!.click();
    flushSync();
    expect(p.s.of('machine.jog')).toEqual([]);
    expect(p.q('middle-ask-text')!.textContent).toContain('Z is not homed, so the height of the nozzle is not known');
    p.b('middle-ask-yes')!.click();
    // The fixture's X travel is 0 to 250 mm.
    expect(p.s.of('machine.jog').map((q) => q.params)).toEqual([{ x: 115 }]);
    p.s.answer('machine.jog', { output: [] });
    await tick();
    p.s.push(delta(state({ machine: { homed: [true, false, false], position: [125, 20.5, 0.5] } })));
    flushSync();
    expect(p.b('middle')!.disabled).toBe(true);
    expect(p.q('middle-now')!.textContent).toContain('✓ X at the center.');
  });

  it('a normal result: modes, the table with the result numbers, the plot arrays, one apply up front, no config text', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    const r = result<ResonanceResult>('measure-x');
    expect(p.q('modes-x')!.textContent).toContain(`Resonance ${r.modes[0].frequency.toFixed(1)} Hz, damping ${r.modes[0].damping.toFixed(3)}`);
    const rows = [...p.q('candidates-x')!.querySelectorAll('tbody tr')];
    expect(rows.length).toBe(r.candidates.length);
    rows.forEach((row, i) => {
      const c = r.candidates[i];
      const cells = [...row.children].map((x) => x.textContent!.trim());
      expect(cells[0]).toBe(i === r.suggested ? `${c.shaper} ← suggested` : c.shaper);
      expect(cells.slice(1, 8)).toEqual([
        c.frequency.toFixed(1),
        c.damping.toFixed(2),
        pctText(c.remaining),
        pctText(c.worst),
        c.passes ? '✓ meets' : '✗ above',
        `${c.length_ms.toFixed(1)} ms`,
        `${c.corner_cut_mm.toFixed(3)} mm`,
      ]);
    });
    // The plot: the frequency axis and one column per curve, as carried.
    expect(plots.length).toBe(1);
    const d = plots[0].data;
    expect(d[0]).toEqual(r.plot.frequency);
    expect(d[1]).toEqual(r.plot.gain);
    expect(d.slice(2, 2 + r.plot.shaped.length)).toEqual(r.plot.shaped);
    expect(d.at(-1)).toEqual(r.plot.coherence);
    expect(plots[0].opts.series.length).toBe(d.length);
    expect(p.step()).toBe('Step 4 of 4: Result for X');
    // The suggestion and its button come before the plot.
    const apply = p.target.querySelector('.btn.primary')!;
    expect(apply.compareDocumentPosition(p.target.querySelector('[role="img"], .plot, figure')!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const best = r.candidates[r.suggested];
    expect(p.q('suggested-x')!.textContent).toContain(`${best.shaper} at ${best.frequency.toFixed(1)} Hz`);
    expect(p.b(`apply-x-${best.shaper}`)!.classList.contains('primary')).toBe(true);
    // All of them are in the folded table too, each with its button.
    expect(p.q('candidates-x')!.closest('details')!.open).toBe(false);
    expect(p.q('candidates-x')!.querySelectorAll('button').length).toBe(r.candidates.length);
    expect(p.q('config-x')).toBeNull();
    expect(p.text()).toContain("saves it in the printer's saved data");
  });

  it('flagged: stated, apply offered; the answer above the target shown in full', async () => {
    const f = flagged();
    const p = await page(await rig(state(), lastWith({ result: f })));
    expect(p.q('flagged-x')!.textContent).toContain('No shaper reaches the 10 % target');
    const s = f.candidates[f.suggested].shaper;
    p.b(`apply-x-${s}`)!.click();
    expect(p.s.last('resonance.apply').params).toEqual({ axis: 'x', shaper: s });
    const { appliedAbove } = await import('./resonance-kit');
    p.s.answer('resonance.apply', appliedAbove(f));
    await tick();
    flushSync();
    expect(p.q('applied-x')!.textContent).toContain('above the 10 % target');
    expect(p.q('applied-x')!.textContent).toContain('in force now and saved to');
    expect(p.q('config-x')).toBeNull();
  });

  it('a response bent by friction leads to the fields too, a narrow sweep does not', async () => {
    const bent = await page(await rig(state(), lastWith({ error: 'there is a peak at about 68 Hz (4.1 times the motors\' motion), but friction bends the response, so ...' })));
    expect(bent.q('stuck-x')).not.toBeNull();
    const narrow = await page(await rig(state(), lastWith({ error: 'there is a peak at about 47 Hz, but the sweep starts too close to it, at 44 Hz, ...' })));
    expect(narrow.q('stuck-x')).toBeNull();
  });

  it('too weak to overcome friction: leads to the strength', async () => {
    const p = await page(await rig(state(), lastWith({ error: 'the shaking was too weak to overcome friction: at 45 Hz ...' })));
    expect(p.q('stuck-x')!.textContent).toContain('Range and strength');
    p.b('again-x')!.click();
    flushSync();
    expect((p.q('range') as HTMLDetailsElement).open).toBe(true);
  });

  it('by magnitude: why nothing is recommended, and the table to pick from', async () => {
    const r = { ...unresolved(), advice: undefined, by_magnitude: true };
    const p = await page(await rig(state(), lastWith({ result: r })));
    expect(p.q('unresolved-x')!.textContent).toContain('height of the response alone');
    expect(p.q('config-x')).toBeNull();
    expect(p.b('pick-x-mzv')!.disabled).toBe(false);
    expect(p.q(`apply-x-${r.candidates[r.suggested].shaper}`)).toBeNull();
  });

  it('a slow glide: why it is not applied, and what to run', async () => {
    const r = { ...unresolved(), advice: 'the glide was too slow for this shaking: measure again with `ks resonance measure x --glide-accel 1800`' };
    const p = await page(await rig(state(), lastWith({ result: r })));
    expect(p.q('unresolved-x')!.textContent).toContain('--glide-accel 1800');
    expect(p.q(`apply-x-${r.candidates[r.suggested].shaper}`)).toBeNull();
  });

  it('a clear frequency with a shape that is not ideal: warned, estimates marked, apply offered', async () => {
    const r = estimated();
    const best = r.candidates[r.suggested];
    const p = await page(await rig(state(), lastWith({ result: r })));
    expect(p.q('estimate-x')!.textContent).toBe(`${ESTIMATE} Check with a test print.`);
    expect(p.q('unresolved-x')).toBeNull();
    const bound = `${Math.max(Math.ceil(best.worst * 100 - 1e-9), 1)} %`;
    expect(p.q('suggested-x')!.textContent).toContain(`probably under ${bound} of the ringing left`);
    const cells = [...p.q('candidates-x')!.querySelector('tr.suggested')!.querySelectorAll('td')].map((td) => td.textContent);
    expect(cells.slice(2, 4)).toEqual(['–', `<${bound}`]);
    expect(p.q('candidates-x')!.textContent).toContain('Worst ±10 %');
    expect(p.b(`apply-x-${best.shaper}`)!.disabled).toBe(false);
  });

  it('an unresolved result of an older daemon, without advice: said in plain words', async () => {
    const p = await page(await rig(state(), lastWith({ result: { ...unresolved(), advice: undefined } })));
    expect(p.q('unresolved-x')!.textContent).toContain('The resonance frequency is not clear, so no shaper is recommended');
  });

  it('unresolved: no figure claimed, nothing suggested, every shaper can still be picked', async () => {
    const p = await page(await rig(state(), lastWith({ result: unresolved() })));
    expect(p.q('unresolved-x')!.textContent).toContain('No shaper is recommended: the resonance frequency is not clear: the strongest peak is near 48.0 Hz');
    expect(p.q('modes-x')!.textContent).toContain('(frequency not clear)');
    expect(p.q('candidates-x')!.textContent).toContain('not known');
    expect(p.q('candidates-x')!.querySelectorAll('button').length).toBe(3);
    expect(p.q('unresolved-x')!.textContent).toContain('You can still pick one yourself');
    expect(p.q('candidates-x')!.querySelector('tr.suggested, .tag')).toBeNull();
    expect(p.target.querySelector('[data-testid^="apply-x-"]')).toBeNull();
    expect(p.q('suggested-x')).toBeNull();
    expect(p.b('again-x')).not.toBeNull();
    p.b('pick-x-mzv')!.click();
    expect(p.s.last('resonance.apply').params).toEqual({ axis: 'x', shaper: 'mzv' });
  });

  it('the latest run gave no result but a response: plotted, its samples saved whole', async () => {
    const plot = { ...result<ResonanceResult>('measure-x').plot, shaped: [] };
    const response = { band: [5, 130] as [number, number], plot, output: ['measured gain, highest per 10 Hz: 1.41 at 89 Hz'] };
    const p = await page(await rig(state(), lastWith({ error: 'only a weak peak', response, samples: 3 })));
    expect(p.q('failed-x')!.textContent).toContain('only a weak peak');
    expect(p.q('response-x')).not.toBeNull();
    expect(p.text()).toContain('1.41 at 89 Hz');
    expect(p.q('older-x')).toBeNull();
    const texts: Blob[] = [];
    const url = vi.spyOn(URL, 'createObjectURL').mockImplementation((b) => (texts.push(b as Blob), 'blob:x'));
    const click = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => {});
    const page1 = { axis: 'x', t_s: 9, notes: ['a sweep'], columns: ['time_s', 'x'], total: 3, from: 0, rows: [[0, 1], [1, 2]] };
    p.b('save-samples-x')!.click();
    await tick();
    expect(p.s.last('resonance.data').params).toEqual({ axis: 'x', from: 0, count: 4096 });
    p.s.answer('resonance.data', page1);
    await new Promise((r) => setTimeout(r));
    expect(p.s.last('resonance.data').params).toEqual({ axis: 'x', from: 2, count: 4096 });
    p.s.answer('resonance.data', { ...page1, from: 2, rows: [[2, 3]] });
    await new Promise((r) => setTimeout(r));
    expect(click).toHaveBeenCalledOnce();
    expect(await new Promise((done) => { const f = new FileReader(); f.onload = () => done(f.result); f.readAsText(texts[0]); })).toBe('# a sweep\ntime_s,x\n0,1\n1,2\n2,3\n');
    // Another sweep in between: nothing is saved, and it says so.
    p.b('save-samples-x')!.click();
    await tick();
    p.s.answer('resonance.data', page1);
    await new Promise((r) => setTimeout(r));
    p.s.answer('resonance.data', { ...page1, t_s: 10, from: 2, rows: [[2, 3]] });
    await new Promise((r) => setTimeout(r));
    flushSync();
    expect(p.q('save-error-x')!.textContent).toContain('another sweep');
    expect(click).toHaveBeenCalledOnce();
    url.mockRestore();
    click.mockRestore();
  });

  it('the latest run gave no result: its message first, the earlier result labelled, its shapers only in the table (review 5)', async () => {
    const l = result<ResonanceLastResult>('last-after-refused');
    const p = await page(await rig(state(), l));
    // The CLI's words (`ks resonance last`).
    expect(p.q('failed-x')!.textContent!.trim()).toBe(`X: the latest run gave no result: ${l.x.error}`);
    expect(p.q('older-x')!.textContent).toContain(`an earlier run of X, measured at ${l.x.result!.t_s.toFixed(0)} s. Measure again, or pick one`);
    const card = p.q('result-x')!.textContent!;
    expect(card.indexOf('the latest run gave no result')).toBeLessThan(card.indexOf('measured at'));
    expect(p.target.querySelector('[data-testid^="apply-x-"]')).toBeNull();
    expect(p.b('again-x')).not.toBeNull();
    expect(p.q('config-x')).toBeNull();
    expect(plots.length).toBe(1);
    p.b('pick-x-zv')!.click();
    expect(p.s.last('resonance.apply').params).toEqual({ axis: 'x', shaper: 'zv' });
  });

  it('a stopped run of this page: the daemon message', async () => {
    const p = await page(await rig());
    p.axis('y');
    p.view.input.from = '20';
    p.view.input.to = '70';
    const c = p.view.check('y');
    replay(p.s, 'resonance.check', 'check-narrow');
    await c;
    const m = p.view.measure('y');
    replay(p.s, 'resonance.measure', 'measure-y-stopped');
    await tick();
    p.s.answer('resonance.last', result('last-after-stopped'));
    await m;
    flushSync();
    // Once, not twice (review 6).
    expect(p.q('result-y')!.textContent!.split(refusal('measure-y-stopped').message).length).toBe(2);
    expect(p.q('measure-error-y')).toBeNull();
    expect(p.q('failed-y')).not.toBeNull();
  });

  it('cleared by a reload or reconnect', async () => {
    const p = await page(await rig(state(), result('last-cleared')));
    expect(p.q('cleared-x')!.textContent).toContain('cleared by a config reload or reconnect');
  });

  it('apply refused: the reason in full', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    p.b('apply-x-zv')!.click();
    replay(p.s, 'resonance.apply', 'apply-cleared');
    await tick();
    flushSync();
    expect(p.q('apply-error-x')!.textContent).toBe(`Apply refused: ${refusal('apply-cleared').message}`);
    // Not saved: the result is not lost.
    expect(p.target.querySelector<HTMLTextAreaElement>('[data-testid="config-x"]')!.value).toBe(result<ResonanceResult>('measure-x').config_text);
  });

  it('an older daemon does not save the shaper: said, with the config text', async () => {
    const f = flagged();
    const p = await page(await rig(state(), lastWith({ result: f })));
    p.b(`apply-x-${f.candidates[f.suggested].shaper}`)!.click();
    const { appliedAbove } = await import('./resonance-kit');
    p.s.answer('resonance.apply', { ...appliedAbove(f), saved: undefined });
    await tick();
    flushSync();
    expect(p.q('applied-x')!.textContent).toContain('lost at a restart');
    expect(p.q('config-x')).not.toBeNull();
  });

  it('a job running: says why, offers nothing', async () => {
    const p = await page(await rig(state({ summary: 'printing' }), result('last-after-x')));
    expect(p.q('blocked')!.textContent).toContain('A print is running');
    for (const id of ['apply-x-zv', 'pick-x-zv', 'pick-x-mzv', 'pick-x-zvd']) expect(p.b(id)!.disabled, id).toBe(true);
    p.b('again-x')!.click();
    flushSync();
    expect(p.b('check-x')!.disabled).toBe(true);
    p.axis('y');
    expect(p.b('check-y')!.disabled).toBe(true);
  });

  it('disconnected: says so; nothing enabled', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    p.s.close();
    flushSync();
    vi.useRealTimers();
    expect(p.q('blocked')!.textContent).toContain('Not connected');
    expect(p.b('apply-x-zv')!.disabled).toBe(true);
  });

  const type = (p: Awaited<ReturnType<typeof page>>, id: string, v: string) => {
    const i = p.target.querySelector<HTMLInputElement>(`[data-testid="${id}"]`)!;
    i.value = v;
    i.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    return i;
  };

  it('typed numbers stay as typed; what is not one blocks Check with a message (review 4)', async () => {
    const p = await page(await rig());
    for (const [id, v] of [['from', '20,5'], ['accel', '1,5e3'], ['accel', '1,234'], ['to', 'abc'], ['from', '-5']]) {
      expect(type(p, id, v).value).toBe(v);
      expect(p.q('field-error')!.textContent, v).toContain(v);
      expect(p.b('check-x')!.disabled).toBe(true);
      type(p, id, '');
    }
    expect(p.b('check-x')!.disabled).toBe(false);
    expect(p.s.of('resonance.check').length).toBe(0);
  });

  it('a reload after a check: Measure disabled, the figures gone, the reason said (review 1)', async () => {
    const p = await page(await rig());
    await checked(p);
    flushSync();
    expect(p.b('measure-x')!.disabled).toBe(false);
    p.s.push(delta(configured()));
    p.s.push(delta(state()));
    flushSync();
    expect(p.b('measure-x')).toBeNull();
    expect(p.q('measure-note-x')).toBeNull();
    expect(p.q('check-result-x')).toBeNull();
    expect(p.q('dropped-x')!.textContent).toContain('Check again');
  });

  it('a cleared result arriving: no table, config text or apply (review 2)', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    p.s.push(delta(configured()));
    p.s.answer('resonance.last', result('last-cleared'));
    await tick();
    flushSync();
    expect(p.q('cleared-x')!.textContent).toContain('cleared by a config reload or reconnect');
    expect(p.q('candidates-x')).toBeNull();
    expect(p.q('config-x')).toBeNull();
    expect(p.b('apply-x-zv')).toBeNull();
  });

  it('different figures than announced are an alert', async () => {
    const p = await page(await rig());
    await checked(p);
    void p.view.measure('x');
    const reply = result<ResonanceResult>('measure-x');
    reply.check.max_accel = 3000;
    p.s.answer('resonance.measure', reply);
    await tick();
    flushSync();
    expect(p.q('differs-x')!.getAttribute('role')).toBe('alert');
    expect(p.q('differs-x')!.textContent).toContain('announced up to 6000 mm/s², the daemon: up to 3000 mm/s²');
  });

  it('a lost connection: no claim about who started it; buttons wait for the new state (review 3, 10)', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    await checked(p);
    void p.view.measure('x');
    p.s.push(delta(measuring()));
    const s2 = await reconnect(p);
    flushSync();
    expect(p.q('running')).not.toBeNull();
    expect(p.text()).not.toContain('another client');
    await serve(s2, state());
    s2.answer('resonance.last', result('last-after-x'));
    await tick();
    flushSync();
    expect(p.q('running')).toBeNull();
    expect(p.text()).not.toContain('was lost while');
    p.b('again-x')!.click();
    flushSync();
    expect(p.b('check-x')!.disabled).toBe(false);
  });

  it('no machine: said, nothing offered', async () => {
    const p = await page(await rig(state({ summary: 'no-device', session: 'none', machine: null })));
    expect(p.q('blocked')!.textContent).toContain('No machine');
    expect(p.b('home-x')!.disabled).toBe(true);
    expect(p.b('check-x')).toBeNull();
  });

  it('values that are not numbers: the card stands and says so (review 9)', async () => {
    const l = result<ResonanceLastResult>('last-after-x');
    const r = l.x.result!;
    r.modes[0].frequency = null as never;
    r.candidates[0].remaining = null as never;
    r.scale = null as never;
    r.plot.gain[0] = null as never;
    const p = await page(await rig(state(), l));
    expect(p.q('missing-x')).not.toBeNull();
    expect(p.q('modes-x')!.textContent).toContain('Resonance – Hz');
    expect([...p.q('candidates-x')!.querySelectorAll('tbody tr')][0].children[3].textContent).toBe('–');
  });

  it('copy claims success only when the browser reports it (review ruling 7)', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    p.b('apply-x-zv')!.click();
    replay(p.s, 'resonance.apply', 'apply-cleared');
    await tick();
    flushSync();
    // jsdom, like a page on plain http, has no clipboard API.
    const exec = vi.fn(() => false);
    document.execCommand = exec;
    p.b('copy-x')!.click();
    await tick();
    flushSync();
    expect(p.q('copied-x')!.textContent).toBe('Not copied: the text is selected, press Ctrl+C to copy.');
    const area = p.target.querySelector<HTMLTextAreaElement>('[data-testid="config-x"]')!;
    expect(area.value.slice(area.selectionStart, area.selectionEnd)).toBe(area.value);
    exec.mockReturnValue(true);
    p.b('copy-x')!.click();
    await tick();
    flushSync();
    expect(p.q('copied-x')!.textContent).toBe('Copied.');
  });
});
