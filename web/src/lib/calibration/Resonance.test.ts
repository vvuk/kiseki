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

import Resonance from './Resonance.svelte';
import type { ResonanceView } from './resonance-view.svelte';
import type { ResonanceLastResult, ResonanceResult } from '../api/types';
import { pctText } from './resonance-view.svelte';
import { LIST } from '../api/objects-testkit';
import { checked, configured, delta, events, flagged, lastWith, measuring, refusal, replay, result, reconnect, rig, serve, state, tick, unresolved } from './resonance-kit';

const mounted: { c: object; view: ResonanceView }[] = [];
async function page(r: Awaited<ReturnType<typeof rig>>) {
  const target = document.createElement('div');
  document.body.appendChild(target);
  const c = mount(Resonance, { target, props: { view: r.view, autostart: false } });
  mounted.push({ c, view: r.view });
  flushSync();
  const q = (id: string) => target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  const b = (id: string) => target.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`);
  const text = () => target.textContent ?? '';
  return { target, q, b, text, ...r };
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
    expect(p.q('unavailable-y')!.textContent).toContain(NO_Y.reason);
    expect(p.b('check-y')!.disabled).toBe(true);
    expect(p.b('measure-y')!.disabled).toBe(true);
    expect(p.q('unavailable-x')).toBeNull();
    expect(p.b('check-x')!.disabled).toBe(false);
    await p.view.check('y');
    expect(p.s.of('resonance.check').length).toBe(0);
  });

  it('without the object, with it null or a field missing: both axes are offered', async () => {
    const o = state();
    for (const c of [null, { resonance_x: null, resonance_y: null }, { probe: null }]) {
      const p = await page(await rig({ ...o, capabilities: c as never }));
      expect(p.q('unavailable-x')).toBeNull();
      expect(p.q('unavailable-y')).toBeNull();
      expect(p.b('check-x')!.disabled).toBe(false);
      expect(p.b('check-y')!.disabled).toBe(false);
    }
  });
});

describe('resonance section', () => {
  it('nothing measured: check offered, measure not before a passing check', async () => {
    const p = await page(await rig());
    expect(p.q('none-x')?.textContent).toContain('No measurement of X since the daemon started.');
    expect(p.b('check-x')!.disabled).toBe(false);
    expect(p.b('measure-x')!.disabled).toBe(true);
    expect(p.text()).toContain('Measure is offered after a check of X with these values has passed.');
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
    const f = p.q('check-result-x')!.textContent!;
    expect(f).toContain('accelerometer toolhead on tool at 1600 Hz (answered, chip id 0xe5)');
    expect(f).toContain('5 to 130 Hz in 62.7 s');
    expect(f).toContain('up to 6000 mm/s²');
    expect(f).toContain('-5.01 to +0.00 mm from 150.00 (a stop at any moment included)');
    expect(f).toContain('30.5 mm/s (a stop at any moment included)');
    expect(p.q('cap')!.textContent).toContain("The config's acceleration cap is 6000 mm/s²");
    expect(p.target.querySelector<HTMLInputElement>('[data-testid="accel"]')!.placeholder).toBe('config: 6000');
    expect(p.text()).toContain('A check is a snapshot: it is dropped after 60 s');
    expect(p.q('measure-note-x')!.textContent).toContain('shakes the printer for about 63 s at up to 6000 mm/s²');
    const m = p.b('measure-x')!;
    expect(m.disabled).toBe(false);
    m.click();
    m.click();
    flushSync();
    expect(p.s.of('resonance.measure').length).toBe(1);
    expect(p.b('measure-x')!.disabled).toBe(true);
    expect(p.b('check-y')!.disabled).toBe(true);
  });

  it('values typed into the fields are sent as numbers; empty fields are left out', async () => {
    const p = await page(await rig());
    const type = (id: string, v: string) => {
      const i = p.target.querySelector<HTMLInputElement>(`[data-testid="${id}"]`)!;
      i.value = v;
      i.dispatchEvent(new Event('input', { bubbles: true }));
    };
    type('from', '20');
    type('to', '70');
    type('accel', '4000');
    flushSync();
    p.b('check-y')!.click();
    expect(p.s.last('resonance.check').params).toEqual({ axis: 'y', f_min: 20, f_max: 70, max_accel: 4000 });
    replay(p.s, 'resonance.check', 'check-narrow');
    await tick();
    type('accel', '');
    flushSync();
    p.b('check-x')!.click();
    expect(p.s.last('resonance.check').params).toEqual({ axis: 'x', f_min: 20, f_max: 70 });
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
    expect(p.b('measure-x')!.disabled).toBe(true);
  });

  it('running (here): progress lines, the stop and what each stop leaves behind', async () => {
    const p = await page(await rig());
    await checked(p);
    void p.view.measure('x');
    p.s.push(delta(measuring()));
    for (const e of events.slice(0, 3)) p.s.push({ topic: 'event', data: e });
    flushSync();
    expect(p.q('progress')!.textContent).toBe('X: 30 Hz');
    const t = p.q('running')!.textContent!;
    expect(t).toContain('Measuring X');
    expect(t).toContain('Closing or reloading this page does not stop it.');
    expect(t).toContain('There is no result. The toolhead stays where the stop leaves it');
    expect(t).toContain('The machine faults: recover it afterwards.');
    expect(p.b('abort')!.disabled).toBe(false);
    expect(p.b('estop')).toBeNull();
    p.b('abort')!.click();
    expect(p.s.of('machine.abort').length).toBe(1);
  });

  it('running (elsewhere): shown, nothing can start', async () => {
    const p = await page(await rig(measuring()));
    expect(p.q('running')!.textContent).toContain('A measurement is running.');
    expect(p.text()).not.toContain('another client');
    expect(p.b('check-x')!.disabled).toBe(true);
    expect(p.b('measure-y')!.disabled).toBe(true);
  });

  it('a normal result: modes, the table with the result numbers, the plot arrays, the config text', async () => {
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
    expect(p.target.querySelector<HTMLTextAreaElement>('[data-testid="config-x"]')!.value).toBe(r.config_text);
    expect(p.text()).toContain('nothing is saved until you paste it there');
    expect(p.q('floor')!.textContent).toContain('about 27 % of a small move');
    expect(p.b('apply-x-zv')!.disabled).toBe(false);
  });

  it('flagged: stated, apply offered; the answer above the target shown in full', async () => {
    const f = flagged();
    const p = await page(await rig(state(), lastWith({ result: f })));
    expect(p.q('flagged-x')!.textContent).toContain('No shaper reaches the 10 % target');
    const s = f.candidates[f.suggested].shaper;
    expect(p.target.querySelector<HTMLTextAreaElement>('[data-testid="config-x"]')!.value).toContain(f.candidates[f.suggested].config_line);
    p.b(`apply-x-${s}`)!.click();
    expect(p.s.last('resonance.apply').params).toEqual({ axis: 'x', shaper: s });
    const { appliedAbove } = await import('./resonance-kit');
    p.s.answer('resonance.apply', appliedAbove(f));
    await tick();
    flushSync();
    expect(p.q('applied-x')!.textContent).toContain('above the 10 % target');
    expect(p.q('applied-x')!.textContent).toContain('in force now, until restart or config reload');
  });

  it('unresolved: no figure claimed, no apply', async () => {
    const p = await page(await rig(state(), lastWith({ result: unresolved() })));
    expect(p.q('unresolved-x')!.textContent).toContain('poorly resolved: the remaining vibration is not known; check with a test print');
    expect(p.q('modes-x')!.textContent).toContain('(poorly resolved)');
    expect(p.q('candidates-x')!.textContent).toContain('not known');
    expect(p.q('candidates-x')!.querySelectorAll('button').length).toBe(0);
    expect(p.q('no-apply-x')).not.toBeNull();
  });

  it('the latest run gave no result: its message first, the earlier result labelled, no apply (review 5)', async () => {
    const l = result<ResonanceLastResult>('last-after-refused');
    const p = await page(await rig(state(), l));
    // The CLI's words (`ks resonance last`).
    expect(p.q('failed-x')!.textContent!.trim()).toBe(`X: the latest run gave no result: ${l.x.error}`);
    expect(p.q('older-x')!.textContent).toBe(`X: measured at ${l.x.result!.t_s.toFixed(0)} s`);
    const card = p.q('result-x')!.textContent!;
    expect(card.indexOf('the latest run gave no result')).toBeLessThan(card.indexOf('measured at'));
    expect(card).toContain('From an earlier run');
    expect(p.q('candidates-x')!.querySelectorAll('button').length).toBe(0);
    expect(p.q('no-apply-x')!.textContent).toContain('earlier run');
    expect(p.target.querySelector<HTMLTextAreaElement>('[data-testid="config-x"]')!.value).toBe(l.x.result!.config_text);
    expect(p.b('copy-x')).not.toBeNull();
    expect(plots.length).toBe(1);
  });

  it('a stopped run of this page: the daemon message', async () => {
    const p = await page(await rig());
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
  });

  it('a job running: says why, offers nothing', async () => {
    const p = await page(await rig(state({ summary: 'printing' }), result('last-after-x')));
    expect(p.q('blocked')!.textContent).toContain('A print is running');
    for (const id of ['check-x', 'check-y', 'measure-x', 'measure-y', 'apply-x-zv', 'apply-x-mzv', 'apply-x-zvd']) {
      expect(p.b(id)!.disabled, id).toBe(true);
    }
  });

  it('disconnected: says so; nothing enabled', async () => {
    const p = await page(await rig(state(), result('last-after-x')));
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    p.s.close();
    flushSync();
    vi.useRealTimers();
    expect(p.q('away')!.textContent).toContain('No connection to the printer.');
    expect(p.b('check-x')!.disabled).toBe(true);
    expect(p.b('apply-x-zv')!.disabled).toBe(true);
  });

  it('marks the values as not live while they are subscribed again and when disconnected', async () => {
    const p = await page(await rig());
    expect(p.text()).not.toContain('values not live');
    // A new generation: the store subscribes again.
    p.s.push(delta({ daemon: {} }, { generation: LIST.generation + 1 }));
    await tick();
    p.s.push({ id: p.s.last('objects.list').id, result: { ...LIST, generation: LIST.generation + 1 } });
    await tick();
    flushSync();
    expect(p.text()).toContain('values not live');
    p.s.push({ id: p.s.last('objects.subscribe').id, result: { generation: LIST.generation + 1, seq: 20, t_s: 2, objects: state() } });
    await tick();
    flushSync();
    expect(p.text()).not.toContain('values not live');
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    p.s.close();
    flushSync();
    vi.useRealTimers();
    expect(p.text()).toContain('values not live');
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
      expect(p.q('axis-x')!.querySelector('.err')!.textContent, v).toContain(v);
      expect(p.b('check-x')!.disabled).toBe(true);
      expect(p.b('measure-x')!.disabled).toBe(true);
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
    expect(p.b('measure-x')!.disabled).toBe(true);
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
    expect(p.q('running')!.textContent).toContain('A measurement is running');
    expect(p.text()).not.toContain('another client');
    await serve(s2, state());
    s2.answer('resonance.last', result('last-after-x'));
    await tick();
    flushSync();
    expect(p.q('running')).toBeNull();
    expect(p.text()).not.toContain('was lost while');
    expect(p.b('check-x')!.disabled).toBe(false);
  });

  it('no machine: said, nothing offered', async () => {
    const p = await page(await rig(state({ summary: 'no-device', session: 'none', machine: null })));
    expect(p.q('blocked')!.textContent).toContain('No machine');
    expect(p.b('check-x')!.disabled).toBe(true);
    expect(p.b('measure-x')!.disabled).toBe(true);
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
