// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The resonance section's requests and states, against exchanges recorded
// from `--sim` daemons (resonance-recorded.json).
import { describe, expect, it, vi } from 'vitest';
import type { ResonanceCheckResult, ResonanceLastResult, ResonanceResult } from '../api/types';
import { LIST } from '../api/objects-testkit';
import { hasMissing, plotModel } from './resonance-plot';
import { BUSY_NOTE, CHECK_TTL_MS, LOST_NOTE, RESONANCE_WANT, differences, lastView, lineFigures, pctText, sweepParams } from './resonance-view.svelte';
import { appliedAbove, checked, configured, daemonText, delta, events, fixture, flagged, lastWith, measuring, params, reconnect, refusal, replay, result, rig, serve, state, tick, unresolved } from './resonance-kit';

const empty = { from: '', to: '', maxAccel: '', perHz: '', glide: '', glideAccel: '' };

describe('the sweep form', () => {
  it('sends only what the user typed', () => {
    expect(sweepParams('x', empty, null)).toEqual({ axis: 'x' });
    expect(sweepParams('y', { from: '20', to: '70', maxAccel: '3000', perHz: '', glide: '', glideAccel: '' }, 6000)).toEqual({ axis: 'y', f_min: 20, f_max: 70, max_accel: 3000 });
  });
  it('refuses what is not a number, a reversed band and an acceleration above the known cap', () => {
    expect(sweepParams('x', { ...empty, from: 'abc' }, null)).toMatch(/From: "abc" is not a positive number/);
    expect(sweepParams('x', { ...empty, from: '70', to: '20' }, null)).toBe('From must be below To (70 to 20 Hz)');
    expect(sweepParams('x', { ...empty, from: '140' }, null, [5, 130])).toBe('From must be below To (140 to 130 Hz)');
    expect(sweepParams('x', { ...empty, maxAccel: '9000' }, 6000)).toMatch(/at most the config's resonance-test max-accel, 6000 mm\/s²/);
    // Before the cap is known the daemon decides (and refuses: see below).
    expect(sweepParams('x', { ...empty, perHz: '150' }, null)).toEqual({ axis: 'x', accel_per_hz: 150 });
    expect(sweepParams('x', { ...empty, perHz: '501' }, null)).toBe('Strength: from 10 to 500 mm/s² per Hz');
    expect(sweepParams('x', { ...empty, glide: '60', glideAccel: '800' }, null)).toEqual({ axis: 'x', glide_distance: 60, glide_accel: 800 });
    // 0 is a value: no glide.
    for (const v of ['0', ' 0 ', '0.0']) expect(sweepParams('x', { ...empty, glide: v }, null)).toEqual({ axis: 'x', glide_distance: 0 });
    for (const v of ['4', '201']) expect(sweepParams('x', { ...empty, glide: v }, null)).toBe('Glide distance: 0 (no glide) or from 5 to 200 mm');
    expect(sweepParams('x', { ...empty, glide: '-0' }, null)).toMatch(/^Glide distance: .* is not a positive number/);
    expect(sweepParams('x', { ...empty, glideAccel: '99' }, null)).toBe('Glide acceleration: from 100 to 5000 mm/s²');
    expect(sweepParams('x', { ...empty, maxAccel: '9000' }, null)).toEqual({ axis: 'x', max_accel: 9000 });
  });
  it('never reinterprets what was typed (review 4)', () => {
    for (const v of ['20,5', '1,5e3', '1,234']) {
      expect(sweepParams('x', { ...empty, maxAccel: v }, null), v).toBe(`Acceleration: "${v}" has a comma; write decimals with a dot and no thousands separators`);
    }
    for (const v of ['abc', '-5', '0', '1e9', '0x10', 'Infinity', '1.2.3', '2 0', '9'.repeat(400)]) {
      expect(sweepParams('x', { ...empty, from: v }, null), v).toMatch(/^From: .* is not a positive number/);
    }
    expect(sweepParams('x', { from: ' 20.5 ', to: '  ', maxAccel: '.5', perHz: '', glide: '', glideAccel: '' }, null)).toEqual({ axis: 'x', f_min: 20.5, max_accel: 0.5 });
  });
  it('takes a range wider than that of the config, within what the daemon sweeps', () => {
    expect(sweepParams('x', { ...empty, from: '2' }, 6000)).toBe('From: a sweep can go from 5 to 150 Hz');
    expect(sweepParams('x', { ...empty, to: '200' }, 6000)).toBe('To: a sweep can go from 5 to 150 Hz');
    expect(sweepParams('x', { from: '5', to: '150', maxAccel: '6000', perHz: '', glide: '', glideAccel: '' }, 6000)).toEqual({ axis: 'x', f_min: 5, f_max: 150, max_accel: 6000 });
  });
});

describe('check', () => {
  it('a passing check keeps its figures and learns the config cap and band', async () => {
    const r = await rig();
    const c = r.view.check('x');
    void r.view.check('x'); // a second click while it runs sends nothing
    expect(r.s.of('resonance.check').map((q) => q.params)).toEqual([{ axis: 'x' }]);
    replay(r.s, 'resonance.check', 'check-pass');
    await c;
    expect(r.view.checks.x?.result).toEqual(result('check-pass'));
    expect(r.view.cap).toBe(6000);
    expect(r.view.band).toEqual([5, 130]);
    expect(r.view.passedCheck('x')).not.toBeNull();
    // Measure X stands for that check only; Y has none.
    expect(r.view.passedCheck('y')).toBeNull();
    r.view.input.to = '70';
    expect(r.view.passedCheck('x')).toBeNull();
    r.view.stop();
  });

  it('a refusal is kept in full, as the daemon wrote it', async () => {
    for (const name of ['check-refused-raise', 'check-no-accel', 'check-not-ready']) {
      const r = await rig();
      r.view.input.maxAccel = name === 'check-refused-raise' ? '9000' : '';
      const c = r.view.check('x');
      expect(r.s.last('resonance.check').params).toEqual(params(name));
      replay(r.s, 'resonance.check', name);
      await c;
      expect(r.view.checks.x?.error).toBe(refusal(name).message);
      expect(r.view.passedCheck('x')).toBeNull();
      r.view.stop();
    }
  });

  it('busy: a note, nothing kept, nothing re-sent', async () => {
    const r = await rig();
    const c = r.view.check('x');
    r.s.refuse('resonance.check', 'busy');
    await c;
    expect(r.view.note).toBe(BUSY_NOTE);
    expect(r.s.of('resonance.check').length).toBe(1);
    r.view.stop();
  });
});

describe('measure', () => {
  it('is sent only after a passing check of the same values, once per click', async () => {
    const r = await rig();
    await r.view.measure('x');
    expect(r.s.of('resonance.measure').length).toBe(0);
    await checked(r);
    const m = r.view.measure('x');
    void r.view.measure('x');
    void r.view.measure('y');
    void r.view.check('y');
    expect(r.view.dropped.x).toBeNull();
    // The check's own range and acceleration, not the form's.
    expect(r.s.of('resonance.measure').map((q) => q.params)).toEqual([{ axis: 'x', f_min: 20, f_max: 70, max_accel: 6000 }]);
    expect(r.s.of('resonance.check').length).toBe(1);
    expect(r.view.measuring).toBe('x');
    // Progress, as the daemon sends it.
    r.s.push(delta(measuring()));
    for (const e of events.slice(0, 4)) r.s.push({ topic: 'event', data: e });
    expect(r.view.running).toBe(true);
    expect(r.view.progress[0]).toMatch(/^X: sweep 20 to 70 Hz in 25.1 s at up to 6000 mm\/s²/);
    expect(r.view.progress.at(-1)).toBe('X: 40 Hz');
    // The normal result: the page reads what the daemon kept.
    replay(r.s, 'resonance.measure', 'measure-x');
    await tick();
    r.s.answer('resonance.last', result('last-after-x'));
    await m;
    expect(r.view.measuring).toBeNull();
    const v = lastView(r.view.last?.x);
    expect(v.kind).toBe('result');
    expect(v.kind === 'result' && v.result).toEqual(result<ResonanceResult>('measure-x'));
    r.view.stop();
  });

  it('a stopped run: its message in full, the latest run gave no result', async () => {
    const r = await rig();
    r.view.input.from = '20';
    r.view.input.to = '70';
    const c = r.view.check('y');
    replay(r.s, 'resonance.check', 'check-narrow');
    await c;
    const m = r.view.measure('y');
    r.s.push(delta(measuring()));
    // Stop is sent while the measure is in flight.
    void r.view.abort();
    expect(r.s.of('machine.abort').length).toBe(1);
    replay(r.s, 'machine.abort', 'abort');
    replay(r.s, 'resonance.measure', 'measure-y-stopped');
    await tick();
    r.s.answer('resonance.last', result('last-after-stopped'));
    await m;
    expect(r.view.measureError.y).toBe(refusal('measure-y-stopped').message);
    expect(r.view.measureError.y).toMatch(/aborted; the excitation stopped at 48 Hz and is at rest -?[\d.]+ mm from where it started \(position kept, no result\)/);
    expect(lastView(r.view.last?.y)).toEqual({ kind: 'failed', error: refusal('measure-y-stopped').message, older: null, response: null });
    r.view.stop();
  });

  it('a run refused after the sweep: the refusal, with the earlier result beside it', () => {
    const l = result<ResonanceLastResult>('last-after-refused');
    // The daemon still holds the older result next to the refusal...
    expect(l.x.result).not.toBeNull();
    expect(l.x.error).toMatch(/there is a peak at about/);
    // ...and the page gets both, as `ks resonance last` prints them.
    expect(lastView(l.x)).toEqual({ kind: 'failed', error: l.x.error, older: l.x.result, response: null });
  });

  it('cleared and never measured are told apart', () => {
    expect(lastView(result<ResonanceLastResult>('last-cleared').x)).toEqual({ kind: 'cleared' });
    expect(lastView(result<ResonanceLastResult>('last-empty').y)).toEqual({ kind: 'none' });
    expect(lastView(undefined)).toEqual({ kind: 'unknown' });
  });

  it('a measurement started elsewhere shows as running; when it ends the page reads the result', async () => {
    const r = await rig(measuring());
    expect(r.view.running).toBe(true);
    expect(r.view.measuring).toBeNull();
    expect(r.view.blocked).toBe('A measurement is running.');
    r.s.push(delta(state()));
    await tick();
    expect(r.s.of('resonance.last').length).toBe(2);
    r.s.answer('resonance.last', result('last-after-x'));
    await tick();
    expect(lastView(r.view.last?.x).kind).toBe('result');
    expect(r.s.of('resonance.measure').length).toBe(0);
    r.view.stop();
  });

  it('a page loaded during a measurement finds it, and a kept result, without sending anything', async () => {
    const r = await rig(measuring(), result('last-after-x'));
    expect(r.view.running).toBe(true);
    expect(lastView(r.view.last?.x).kind).toBe('result');
    expect(r.s.sent.map((q) => q.method).sort()).toEqual(['objects.list', 'objects.subscribe', 'resonance.last', 'subscribe']);
    r.view.stop();
  });

  it('a lost connection does not end the measurement on the page, and nothing is re-sent', async () => {
    const r = await rig();
    await checked(r);
    const m = r.view.measure('x');
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    r.s.close();
    await m;
    expect(r.view.note).toBe(LOST_NOTE);
    expect(r.view.measureError.x).toBeNull();
    vi.advanceTimersByTime(600);
    vi.useRealTimers();
    const s2 = r.sockets[1];
    s2.onopen?.();
    s2.push(fixture.hello);
    await tick();
    await serve(s2, measuring());
    expect(r.view.running).toBe(true);
    expect(s2.of('resonance.measure').length).toBe(0);
    expect(s2.of('resonance.last').length).toBe(1);
    r.view.stop();
  });
});

describe('apply', () => {
  it('accepted: the daemon output as it is', async () => {
    const r = await rig(state(), result('last-after-x'));
    const a = r.view.apply('x', 'zv');
    void r.view.apply('x', 'mzv');
    expect(r.s.of('resonance.apply').map((q) => q.params)).toEqual([{ axis: 'x', shaper: 'zv' }]);
    replay(r.s, 'resonance.apply', 'apply-x');
    await a;
    expect(r.view.applied.x?.ok?.output).toEqual(result<{ output: string[] }>('apply-x').output);
    expect(r.view.applied.x?.ok?.output[0]).toMatch(/in force now and saved to/);
    r.view.stop();
  });

  it('accepted above the target: both lines shown', async () => {
    const f = flagged();
    const r = await rig(state(), lastWith({ result: f }));
    const a = r.view.apply('x', f.candidates[f.suggested].shaper);
    r.s.answer('resonance.apply', appliedAbove(f));
    await a;
    expect(r.view.applied.x?.ok?.output[1]).toMatch(/above the 10 % target/);
    r.view.stop();
  });

  it('refused: the reason in full', async () => {
    for (const name of ['apply-y-after-stopped', 'apply-cleared', 'apply-none']) {
      const r = await rig();
      const a = r.view.apply('y', 'zv');
      replay(r.s, 'resonance.apply', name);
      await a;
      expect(r.view.applied.y?.error).toBe(refusal(name).message);
      r.view.stop();
    }
  });
});

describe('states', () => {
  it('a job running or paused: nothing is sent', async () => {
    for (const summary of ['printing', 'paused'] as const) {
      const r = await rig(state({ summary }), result('last-after-x'));
      expect(r.view.blocked).toMatch(/the daemon refuses a measurement and apply until it has ended/);
      await r.view.check('x');
      await r.view.measure('x');
      await r.view.apply('x', 'zv');
      expect(r.s.of('resonance.check').length + r.s.of('resonance.measure').length + r.s.of('resonance.apply').length).toBe(0);
      r.view.stop();
    }
    // What the daemon says if a request gets there anyway.
    expect(refusal('measure-during-job').message).toBe('resonance.measure: not while printing');
  });

  it('a machine that is not ready: no check or measurement, apply still possible', async () => {
    const r = await rig(state({ summary: 'faulted', machine: { state: 'faulted', homed: [false, false, false] } }));
    expect(r.view.blockedMeasure).toMatch(/^The machine is faulted: a check or measurement needs it ready/);
    expect(r.view.blocked).toBeNull();
    await r.view.check('x');
    expect(r.s.of('resonance.check').length).toBe(0);
    r.view.stop();
  });

  it('disconnected: nothing can start', async () => {
    const r = await rig();
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    r.s.close();
    expect(r.view.blocked).toBe('Not connected to the daemon.');
    await r.view.check('x');
    vi.useRealTimers();
    expect(r.s.of('resonance.check').length).toBe(0);
    r.view.stop();
  });
});

describe('the result as shown', () => {
  it('percentages are written as the daemon writes them', () => {
    expect(pctText(0.0023)).toBe('<1 %');
    expect(pctText(0.0712)).toBe('7 %');
  });

  it('the plot gets the arrays the result carries, column by column', () => {
    const r = result<ResonanceResult>('measure-x');
    const p = plotModel(r);
    const n = r.plot.frequency.length;
    expect(n).toBeGreaterThan(10);
    expect(p.data[0]).toEqual(r.plot.frequency);
    expect(p.data[1]).toEqual(r.plot.gain);
    r.plot.shaped.forEach((s, i) => expect(p.data[2 + i]).toEqual(s));
    expect(p.data[2 + r.plot.shaped.length]).toEqual(r.plot.coherence);
    expect(p.data.every((c) => c.length === n)).toBe(true);
    expect(p.series.map((s) => s.label)).toEqual(['measured |H|', 'after zv (suggested)', 'after mzv', 'after zvd', 'coherence']);
    expect(p.series.at(-1)?.scale).toBe('coherence');
    expect(p.marks).toEqual(r.modes.map((m) => ({ frequency: m.frequency, label: `${m.frequency.toFixed(1)} Hz` })));
    expect(p.unused).toBe(r.plot.used.filter((u) => !u).length);
  });

  it('says which bins were left out, and survives values that are not numbers', () => {
    const r = result<ResonanceResult>('measure-x');
    expect(hasMissing(r)).toBe(false);
    r.plot.used = r.plot.used.map((_, i) => ![0, 1, 2, 7].includes(i));
    const f = r.plot.frequency.map((v) => v.toFixed(1));
    expect(plotModel(r).unusedAt).toBe(`${f[0]} to ${f[2]} Hz, ${f[7]} Hz`);
    // serde_json writes a non-finite float as null.
    r.plot.frequency[3] = null as never;
    r.plot.gain[4] = null as never;
    r.modes[0].frequency = null as never;
    const p = plotModel(r);
    expect(hasMissing(r)).toBe(true);
    expect(p.data[0].length).toBe(r.plot.frequency.length - 1);
    expect(p.data[0]).not.toContain(null);
    expect(p.data[1][3]).toBeNull();
    expect(p.marks).toEqual([]);
    expect(pctText(null as never)).toBe('–');
  });

  it("the kit's daemon text is the recorded daemon's, and its made-up results agree with themselves", () => {
    const r = result<ResonanceResult>('measure-x');
    expect(daemonText(r)).toEqual({ config_text: r.config_text, output: r.output });
    const f = flagged();
    expect(f.config_text).toContain(f.candidates[f.suggested].config_line);
    expect(f.config_text).toMatch(/at most \d+ % if .*; above the 10 % target$/);
    expect(f.candidates.every((c) => !c.passes && c.worst > 0.1)).toBe(true);
    expect(unresolved().config_text).toMatch(/the resonance frequency is not clear, so this shaper may be wrong: check with a test print$/);
    expect(unresolved().config_text).not.toContain('%');
  });
});

describe('a check is a snapshot (review 1)', () => {
  type R = Awaited<ReturnType<typeof rig>>;
  const note = (topic: string, data: unknown) => (r: R) => r.s.push({ topic, data });
  const doc = (d: ReturnType<typeof state>) => (r: R) => r.s.push(delta(d));
  const event = (message: string) => note('event', { seq: 9, t_s: 1, level: 'info', message, progress: null });

  const triggers: [string, (r: R) => void, RegExp][] = [
    ['a config reload seen as a bring-up', doc(configured()), /the machine was configured/],
    ['no machine', doc(state({ machine: null, session: 'none', summary: 'no-device' })), /no machine/],
    ['a fault or halt', doc(state({ summary: 'faulted', machine: { state: 'faulted' } })), /the machine was faulted/],
    ['a print', doc(state({ summary: 'printing' })), /a print started/],
    ['another command', doc(state({ running: 'machine.home' })), /the daemon ran machine.home/],
    ["another client's measurement", doc(measuring()), /the daemon ran resonance.measure/],
    ['the toolhead elsewhere', doc(state({ machine: { position: [11, 20.5, 0.5] } })), /moved/],
    ['homing changed', doc(state({ machine: { homed: [true, true, false] } })), /moved/],
    ['G-code from any client', note('console', fixture.notifications.console.data), /G-code was run/],
    ['a reload event', event('config reload: a new config applies'), /reloaded/],
    ['the session ending', event('session ended (motors released, heaters off)'), /reloaded or the session ended/],
    ["any client's apply to the same axis", event('resonance.apply: X input-shaper "mzv" in force, saved to /tmp/p.saved-data.kdl'), /a shaper was applied to X/],
    ['a config.reload command', doc(state({ running: 'config.reload' })), /the daemon ran config.reload/],
  ];

  for (const [name, trigger, why] of triggers) {
    it(`is dropped by ${name}`, async () => {
      const r = await rig();
      await checked(r);
      expect(r.view.passedCheck('x')).not.toBeNull();
      trigger(r);
      expect(r.view.passedCheck('x')).toBeNull();
      expect(r.view.dropped.x).toMatch(why);
      // Ready and idle again: still no check, nothing is sent.
      r.s.push(delta(state()));
      await r.view.measure('x');
      expect(r.s.of('resonance.measure').length).toBe(0);
      r.view.stop();
    });
  }

  const appliedY = event('resonance.apply: Y input-shaper "zv" in force, saved to /tmp/p.saved-data.kdl');

  it("stands through this page's apply to the other axis; the same axis discards it", async () => {
    const r = await rig(state(), result('last-after-x'));
    await checked(r);
    const y = r.view.apply('y', 'zv');
    r.s.push(delta(state({ running: 'resonance.apply' })));
    appliedY(r);
    r.s.push(delta(state()));
    r.s.answer('resonance.apply', result('apply-x'));
    await y;
    expect(r.view.passedCheck('x')).not.toBeNull();
    // Dropped at the click, whatever the daemon answers.
    const x = r.view.apply('x', 'zv');
    expect(r.view.passedCheck('x')).toBeNull();
    expect(r.view.dropped.x).toBe('a shaper was applied to X');
    replay(r.s, 'resonance.apply', 'apply-none');
    await x;
    r.view.stop();
  });

  it("stands through another client's apply to the other axis, also while being checked", async () => {
    const r = await rig();
    await checked(r);
    r.s.push(delta(state({ running: 'resonance.apply' })));
    appliedY(r);
    r.s.push(delta(state()));
    expect(r.view.passedCheck('x')).not.toBeNull();
    const c = r.view.check('x');
    appliedY(r);
    replay(r.s, 'resonance.check', 'check-narrow');
    await c;
    expect(r.view.passedCheck('x')).not.toBeNull();
    r.view.stop();
  });

  it('stands through its own queue entry and an unchanged state', async () => {
    const r = await rig();
    await checked(r);
    r.s.push(delta(state({ running: 'resonance.check' })));
    r.s.push(delta(state()));
    expect(r.view.passedCheck('x')).not.toBeNull();
    expect(r.s.of('resonance.last').length).toBe(1);
    r.view.stop();
  });

  it('is dropped by a new connection, with the cap and range it taught', async () => {
    const r = await rig();
    const c = r.view.check('x');
    replay(r.s, 'resonance.check', 'check-pass');
    await c;
    expect(r.view.cap).toBe(6000);
    await reconnect(r);
    expect(r.view.checks.x).toBeNull();
    expect([r.view.cap, r.view.band]).toEqual([null, null]);
    r.view.stop();
  });

  it('is dropped when the daemon says its results were cleared', async () => {
    const r = await rig(state(), result('last-after-x'));
    await checked(r);
    const read = r.view.readLast();
    r.s.answer('resonance.last', result('last-cleared'));
    await read;
    expect(r.view.passedCheck('x')).toBeNull();
    expect(r.view.dropped.x).toMatch(/cleared/);
    r.view.stop();
  });

  it('expires', async () => {
    const r = await rig();
    vi.useFakeTimers({ toFake: ['setTimeout', 'Date'] });
    await checked(r);
    vi.advanceTimersByTime(CHECK_TTL_MS - 1);
    expect(r.view.passedCheck('x')).not.toBeNull();
    vi.advanceTimersByTime(1);
    expect(r.view.passedCheck('x')).toBeNull();
    expect(r.view.dropped.x).toBe('it was older than 60 s');
    // A hidden tab's late timer: Measure looks at the age itself.
    await checked(r);
    vi.setSystemTime(Date.now() + CHECK_TTL_MS);
    await r.view.measure('x');
    expect(r.s.of('resonance.measure').length).toBe(0);
    vi.useRealTimers();
    r.view.stop();
  });

  it('does not stand if the machine changed while it was answered', async () => {
    const r = await rig();
    const c = r.view.check('x');
    r.s.push({ topic: 'console', data: fixture.notifications.console.data });
    replay(r.s, 'resonance.check', 'check-pass');
    await c;
    expect(r.view.passedCheck('x')).toBeNull();
    expect(r.view.dropped.x).toMatch(/while it was being checked/);
    r.view.stop();
  });

  it('after a change the page did not see, Measure still sends what it announced', async () => {
    // The reviewer's sequence: checked at 3000, the config's cap raised to
    // 6000 and reloaded without the page noticing anything.
    const r = await rig();
    const c = r.view.check('x');
    r.s.answer('resonance.check', { ...result<ResonanceCheckResult>('check-pass'), max_accel: 3000, accel_per_hz: 150, glide_distance: 0, glide_accel: 400 });
    await c;
    void r.view.measure('x');
    expect(r.s.last('resonance.measure').params).toEqual({ axis: 'x', f_min: 5, f_max: 130, max_accel: 3000, accel_per_hz: 150, glide_distance: 0, glide_accel: 400 });
    r.view.stop();
  });

  it('a lowered cap is the refusal in full', async () => {
    const r = await rig();
    await checked(r);
    const m = r.view.measure('x');
    const message = "max_accel 6000 mm/s²: a run may only lower resonance-test max-accel (2000 mm/s²)";
    r.s.refuse('resonance.measure', 'refused', message);
    await tick();
    r.s.answer('resonance.last', result('last-empty'));
    await m;
    expect(r.view.measureError.x).toBe(message);
    r.view.stop();
  });

  it("the daemon's pre-flight line is read as the check it matches", () => {
    const f = lineFigures(events[0].message.replace(/^resonance: /, ''))!;
    expect(differences(result<ResonanceCheckResult>('check-narrow'), f)).toEqual([]);
    expect(differences({ ...f, max_accel: 3000 }, f)).toEqual(['acceleration: announced up to 3000 mm/s², the daemon: up to 6000 mm/s²']);
    expect(lineFigures('X: 40 Hz')).toBeNull();
  });

  it('figures that differ from the announced ones are said: in the progress line and in the reply', async () => {
    const r = await rig();
    const c = r.view.check('x');
    r.s.answer('resonance.check', { ...result<ResonanceCheckResult>('check-narrow'), max_accel: 3000 });
    await c;
    const m = r.view.measure('x');
    r.s.push({ topic: 'event', data: events[0] });
    expect(r.view.differs.x).toEqual(['acceleration: announced up to 3000 mm/s², the daemon: up to 6000 mm/s²']);
    const reply = result<ResonanceResult>('measure-x');
    reply.check.start = 140;
    r.s.answer('resonance.measure', reply);
    await tick();
    r.s.answer('resonance.last', result('last-after-x'));
    await m;
    expect(r.view.differs.x?.[0]).toMatch(/^acceleration: announced up to 3000/);
    expect(r.view.differs.x?.[1]).toMatch(/^travel: announced .* from 150.00, the daemon: .* from 140.00$/);
    r.view.stop();
  });
});

describe('the results follow the daemon (review 2)', () => {
  const cleared = async (trigger: (r: Awaited<ReturnType<typeof rig>>) => Promise<void> | void) => {
    const r = await rig(state(), result('last-after-x'));
    await trigger(r);
    await tick();
    r.sockets.at(-1)!.answer('resonance.last', result('last-cleared'));
    await tick();
    expect(lastView(r.view.last?.x)).toEqual({ kind: 'cleared' });
    r.view.stop();
  };
  it('read again after a bring-up seen in the state', () => cleared((r) => r.s.push(delta(configured()))));
  it('read again after a reload event', () => cleared((r) => r.s.push({ topic: 'event', data: { seq: 1, t_s: 1, level: 'info', message: 'config reload: a new config applies', progress: null } })));
  it('read again after a reload command ran', () =>
    cleared((r) => {
      r.s.push(delta(state({ running: 'config.reload' })));
      r.s.push(delta(state()));
    }));
  it('read again on a new connection', () =>
    cleared(async (r) => {
      const s2 = await reconnect(r);
      expect(r.view.last).toBeNull();
      await serve(s2, state());
    }));
  it('read again when an apply is refused', () =>
    cleared(async (r) => {
      const a = r.view.apply('x', 'zv');
      replay(r.s, 'resonance.apply', 'apply-cleared');
      await a;
    }));

  it('many reasons at once give one read after the one in flight', async () => {
    const r = await rig();
    for (let i = 0; i < 20; i++) r.s.push({ topic: 'event', data: { seq: i, t_s: 1, level: 'info', message: 'session ended', progress: null } });
    expect(r.s.of('resonance.last').length).toBe(2);
    r.s.answer('resonance.last', result('last-empty'));
    await tick();
    expect(r.s.of('resonance.last').length).toBe(3);
    r.view.stop();
  });
});

describe('after a new connection (review 3, 10)', () => {
  it('nothing starts until a state has arrived, and the lost note goes with it', async () => {
    const r = await rig(state(), result('last-after-x'));
    await checked(r);
    const m = r.view.measure('x');
    const s2 = await reconnect(r);
    await m;
    expect(r.view.note).toBe(LOST_NOTE);
    expect(r.view.blocked).toBe("Waiting for the daemon's state.");
    await r.view.check('x');
    await r.view.apply('x', 'zv');
    expect(s2.of('resonance.check').length + s2.of('resonance.apply').length).toBe(0);
    await serve(s2, state());
    expect(r.view.note).toBeNull();
    expect(r.view.blocked).toBeNull();
    r.view.stop();
  });
});

describe('apply on another row (review 8)', () => {
  it("sends that row's shaper and shows the daemon's answer", async () => {
    const r = await rig(state(), result('last-after-x'));
    const a = r.view.apply('x', 'mzv');
    expect(r.s.last('resonance.apply').params).toEqual(params('apply-x-mzv'));
    replay(r.s, 'resonance.apply', 'apply-x-mzv');
    await a;
    expect(r.view.applied.x?.ok?.output).toEqual(result<{ output: string[] }>('apply-x-mzv').output);
    expect(r.view.applied.x?.ok?.output[0]).toContain('input-shaper "mzv"');
    r.view.stop();
  });
});

describe('the object model (ksk-ehyq)', () => {
  it('nothing is subscribed or read on the state topic, on any connection', async () => {
    const r = await rig();
    await reconnect(r);
    await serve(r.sockets[1], state());
    for (const s of r.sockets) {
      expect(s.of('subscribe').map((q) => q.params)).toEqual([{ topics: ['event', 'console'] }]);
      expect(s.of('state.get')).toEqual([]);
      expect(s.of('objects.subscribe').map((q) => q.params)).toEqual([{ select: expect.objectContaining({ ...RESONANCE_WANT, config: expect.arrayContaining(['axes']) }) }]);
    }
    r.view.stop();
  });

  it('the results are read after the objects, so a run ending before them is not missed', async () => {
    const r = await rig();
    const s2 = await reconnect(r);
    expect(s2.of('resonance.last')).toEqual([]);
    await serve(s2, state());
    expect(s2.of('resonance.last').length).toBe(1);
    r.view.stop();
  });

  it('nothing starts while a new generation is subscribed again', async () => {
    const r = await rig();
    r.s.push(delta({}, { generation: 99 }));
    await tick();
    r.s.answer('objects.list', LIST);
    await tick();
    expect(r.view.blocked).toBe("Waiting for the daemon's state.");
    await r.view.check('x');
    expect(r.s.of('resonance.check').length).toBe(0);
    await serve(r.s, state());
    expect(r.view.blocked).toBeNull();
    r.view.stop();
  });

  it('asks about the login after a lost socket', async () => {
    let lost = 0;
    const r = await rig(state(), result('last-empty'), () => lost++);
    expect(lost).toBe(0);
    // A refused handshake looks like a lost connection to a page.
    r.s.close();
    expect(lost).toBe(1);
    r.view.stop();
  });
});
