// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
// @vitest-environment jsdom
// The Calibrate page over a fake socket: which tools are listed and which
// one opens, what stays visible of a run elsewhere, and the steps of the
// heaters, the load cell and the bed mesh from the daemon's state.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';

vi.mock('uplot', () => ({
  default: class {
    destroy() {}
    setSize() {}
  },
}));

import { ALL, delta, serve, tick } from '../api/objects-testkit';
import type { ConsoleEntry, HeaterCalibrateResult, HeaterLast, ObjectValue } from '../api/types';
import { panelDef } from '../panels/registry';
import { cleanup, panel, type Rig } from '../panels/printing/testkit.svelte';
import { CAPS_ALL, CAPS_GANTRY, fixture, session } from './testkit';
import { askGuard } from '../control/ask.svelte';
import { calibrationBusy, runningTool, sectionOf, stopText } from './tools';

type Objs = Record<string, ObjectValue | null>;
const v = (o: unknown) => o as ObjectValue;
const homed = (h: boolean) => ({ x: h, y: h, z: h });
const heater = (over: object = {}) => v({ ...ALL['heaters.bed'], temp: 22, target: 0, control: 'model', kind: 'hotend', max_target: 285, ...over });
const daemon = (over: object = {}) => v({ ...ALL.daemon, summary: 'idle', queue_running: null, ...over });
const toolhead = (h: boolean) => v({ ...ALL.toolhead, homed: homed(h) });
const eddy = (over: object | null) => v(over === null ? { ...ALL['calibration.eddy'], probe: null, session: null } : { ...ALL['calibration.eddy'], session: null, last_result: null, closed: null, ...over });
const LOAD_CELL = v({ kind: 'load_cell', offset: { x: 0, y: 0 }, z_endstop: true });

/** An idle printer with a hotend, a bed and a hand-set fan; no probe. */
const base = (over: Objs = {}): Objs => ({
  daemon: daemon(),
  machine: v({ ...ALL.machine, state: 'ready' }),
  toolhead: toolhead(true),
  capabilities: v(CAPS_ALL),
  mesh: v({ mesh: null, age_s: null }),
  'calibration.eddy': eddy(null),
  'probes.eddy': null,
  'heaters.bed': null,
  'heaters.hotend': heater(),
  'heaters.plate': heater({ kind: 'bed', max_target: 110 }),
  'fans.part': v({ duty: 0, set_duty: 0, heater: null, rule: null, forced: false }),
  'fans.board': v({ duty: 0, set_duty: 0, heater: null, rule: 'with-motors', forced: false }),
  'fans.hotend': v({ duty: 0, set_duty: 0, heater: 'hotend', rule: null, forced: false }),
  ...over,
});

const LAST = (heaters: Partial<HeaterLast>[] = []) => ({ heaters: heaters.map((h) => ({ heater: 'hotend', result: null, error: null, gains: null, cleared: false, ...h })) });
const PID: HeaterCalibrateResult = {
  heater: 'hotend',
  pid: { gains: { kp: 0.1673, ki: 0.006861, kd: 0.294 }, ziegler_nichols: { kp: 0.2208, ki: 0.039847, kd: 0.306 }, period: 11.1, swing: 3.5 },
  seconds: 134,
  config_text: 'control "pid" { kp 0.1673; ki 0.006861; kd 0.294; }',
  saved: '/etc/kiseki/p.saved-data.kdl',
  output: [],
};
const MODEL: HeaterCalibrateResult = {
  heater: 'hotend',
  model: { gain: 607, time_constant: 230, dead_time: 1.7, fan_loss: 0.51, ambient: 22 },
  rms: 0.039,
  seconds: 195,
  config_text: 'control "model" { gain 607; }',
  saved: '/etc/kiseki/p.saved-data.kdl',
  output: [],
};

/** The page on `over`; `last`: the answer to `heater.last` (null: an older
 *  daemon refuses it). */
async function page(over: Objs = {}, last: object | null = LAST()) {
  let cur = base(over);
  const r = await panel('calibration', cur);
  /** Answer what the page asks: a tool shown for the first time follows
   *  more objects, and the heaters read their last results. */
  const settle = async (l: object | null = last) => {
    await tick();
    const { s } = r;
    const open = (m: string) => s.of(m).length > answered[m];
    if (open('objects.list')) {
      answered['objects.list'] = s.of('objects.list').length;
      const held = Object.fromEntries(Object.entries(cur).filter(([, o]) => o !== null)) as Record<string, ObjectValue>;
      await serve(s, held, delta({}).data.seq);
      s.push(delta({}, { removed: Object.keys(cur).filter((k) => cur[k] === null) }));
    }
    if (open('heater.last')) {
      answered['heater.last'] = s.of('heater.last').length;
      if (l) s.answer('heater.last', l);
      else s.refuse('heater.last', 'bad-request', 'unknown method');
    }
    await r.flush();
  };
  const answered: Record<string, number> = { 'objects.list': 1, 'heater.last': 0 };
  await settle();
  await settle();
  const tabs = () => [...r.target.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  return {
    ...r,
    settle,
    tabs,
    names: () => tabs().map((t) => t.firstChild!.textContent),
    open: () => tabs().find((t) => t.getAttribute('aria-selected') === 'true')!.firstChild!.textContent,
    step: () => r.text('step-title'),
    async go(testid: string) {
      r.click(r.q(testid));
      await settle();
    },
    async set(d: Record<string, ObjectValue>) {
      cur = { ...cur, ...d };
      r.s.push(delta(d));
      await r.flush();
    },
  };
}
let seq = 100;
const event = (r: Rig, message: string, progress: string | null = null, t_s = 50) => r.s.push({ topic: 'event', data: { seq: seq++, t_s, level: 'info', message, progress, motors: null, nozzle_on_bed: false } });
const row = (r: Rig, line: string, output: string[] = [], error: ConsoleEntry['error'] = null, t_s = 60) =>
  r.s.push({ topic: 'console', data: { seq: seq++, t_s, line, output, error, truncated: false } });

beforeEach(() => {
  location.hash = '';
  sessionStorage.clear();
});
afterEach(cleanup);

describe('which tools, which one opens', () => {
  it('lists only the tools the printer has the hardware for', async () => {
    expect((await page()).names()).toEqual(['Heaters', 'Bed mesh', 'Input shaper']);
    cleanup();
    expect((await page({ 'calibration.eddy': eddy({}) })).names()).toEqual(['Heaters', 'Eddy probe', 'Bed mesh', 'Input shaper']);
    cleanup();
    expect((await page({ 'probes.nozzle': LOAD_CELL })).names()).toEqual(['Heaters', 'Load cell', 'Bed mesh', 'Input shaper']);
    cleanup();
    // No machine to ask: the eddy probe is offered as before.
    expect((await page({ machine: v({ ...ALL.machine, state: null }), 'calibration.eddy': null })).names()).toContain('Eddy probe');
  });

  it('every tool has an address; resonance still opens the input shaper', async () => {
    const at = (s: string) => sectionOf(`#/calibrate?section=${s}`);
    expect(['heaters', 'eddy-probe', 'load-cell', 'bed-mesh', 'input-shaper'].map(at)).toEqual(['heaters', 'eddy-probe', 'load-cell', 'bed-mesh', 'input-shaper']);
    expect(at('resonance')).toBe('input-shaper');
    expect(at('nothing')).toBeNull();
    expect(sectionOf('#/calibrate')).toBeNull();
    location.hash = '#/calibration?section=resonance';
    const p = await page();
    expect(p.open()).toBe('Input shaper');
    // Pressing another tab drops the section, so a reload does not undo it.
    await p.go('tool-bed-mesh');
    expect(p.open()).toBe('Bed mesh');
    expect(location.hash).toBe('#/calibration');
  });

  it('an address naming a tool the printer lacks: said, the first one opens', async () => {
    location.hash = '#/calibrate?section=load-cell';
    const p = await page();
    expect(p.open()).toBe('Heaters');
    expect(p.text('missing')).toContain('no load cell');
  });

  it('opens the one that runs, else the last one used, else the first', async () => {
    expect((await page()).open()).toBe('Heaters');
    cleanup();
    let p = await page();
    await p.go('tool-bed-mesh');
    cleanup();
    expect((await page()).open()).toBe('Bed mesh');
    cleanup();
    p = await page({ 'calibration.eddy': eddy({ session: session() }) });
    expect(p.open()).toBe('Eddy probe');
  });

  it('never moves the user: a run that starts elsewhere shows as a line with its stop', async () => {
    const p = await page();
    await p.go('tool-bed-mesh');
    await p.set({ daemon: daemon({ queue_running: 'heater.calibrate' }), 'heaters.hotend': heater({ control: 'calibration' }) });
    expect(p.open()).toBe('Bed mesh');
    expect(p.q('tool-heaters')!.textContent).toContain('running');
    expect(p.text('elsewhere')).toContain('calibrating heater "hotend"');
    // A heater's stop does not halt the machine: nothing is said.
    expect(p.text('elsewhere-stop')).toBe('Stop');
    p.click(p.q('elsewhere-stop'));
    expect(p.sent('machine.abort').length).toBe(1);
    await p.go('elsewhere-show');
    expect(p.open()).toBe('Heaters');
    expect(p.q('elsewhere')).toBeNull();
    expect(p.q('heater-stop')).not.toBeNull();
  });

  it('switching sends nothing; an open eddy session keeps its abort', async () => {
    const p = await page({ 'calibration.eddy': eddy({ session: session() }) });
    await p.go('tool-heaters');
    await p.settle();
    await p.go('tool-eddy-probe');
    await p.go('tool-bed-mesh');
    expect(p.actions().filter((a) => a.method !== 'heater.last')).toEqual([]);
    p.click(p.q('elsewhere-stop'));
    expect(p.sent('eddy.abort').length).toBe(1);
  });

  it('tabs: one in the tab order, arrows and Home and End move and open', async () => {
    const p = await page();
    const press = async (key: string) => {
      p.tabs().find((t) => t.tabIndex === 0)!.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }));
      await p.flush();
    };
    expect(p.tabs().map((t) => t.tabIndex)).toEqual([0, -1, -1]);
    await press('ArrowRight');
    expect(p.open()).toBe('Bed mesh');
    expect(document.activeElement).toBe(p.q('tool-bed-mesh'));
    await press('End');
    expect(p.open()).toBe('Input shaper');
    await press('ArrowRight');
    expect(p.open()).toBe('Heaters');
    await press('ArrowLeft');
    await press('Home');
    expect(p.open()).toBe('Heaters');
    expect(p.q('tool')!.getAttribute('aria-labelledby')).toBe(p.q('tool-heaters')!.id);
  });

  it('a lost connection shows once, for every tool; a working one not at all', async () => {
    const p = await page();
    expect(p.target.querySelector('.chips')).toBeNull();
    expect(p.target.textContent).not.toContain('values not live');
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    p.s.close();
    flushSync();
    vi.useRealTimers();
    expect(p.text('away')).toContain('No connection');
    expect(p.target.textContent).toContain('values not live');
    expect(p.target.querySelectorAll('.chips').length).toBe(1);
  });

  it('the panel is not removed while something of it runs, whichever tool', async () => {
    const def = panelDef('calibration')!;
    const p = await page({ 'probes.nozzle': LOAD_CELL });
    const busy = () => def.busy!(p.app.objs.narrow(def.want), p.app);
    expect(busy()).toBeNull();
    await p.set({ 'heaters.hotend': heater({ control: 'calibration' }) });
    expect(busy()).toContain('heater calibration');
    await p.set({ 'heaters.hotend': heater(), daemon: daemon({ queue_running: 'gcode.run' }) });
    // A console line of another client that is none of the page's.
    expect(busy()).toBeNull();
    // Another client's mesh: known by its progress, until its line answers.
    event(p, 'bed-mesh: point 3 of 25', 'bed-mesh', 70);
    expect(busy()).toContain('bed mesh');
    row(p, 'BED_MESH_CALIBRATE', [], null, 71);
    expect(busy()).toBeNull();
    void p.app.run('gcode.run', { line: 'LOAD_CELL_READ' });
    expect(calibrationBusy(p.app.objs.narrow(def.want), p.app)).toContain('load cell');
    p.s.answer('gcode.run', { output: [] });
    await p.flush();
    expect(busy()).toBeNull();
  });
});

describe('heaters', () => {
  const start = async (p: Awaited<ReturnType<typeof page>>) => {
    p.click(p.q('heater-start'));
    p.click(p.q('heater-ask-yes'));
    await p.flush();
  };
  const run = { daemon: daemon({ queue_running: 'heater.calibrate' }), 'heaters.hotend': heater({ control: 'calibration', temp: 80 }) };
  const idle = { daemon: daemon(), 'heaters.hotend': heater({ control: 'pid' }) };

  it('model with a fan: asks first, one request; only hand-set fans are offered', async () => {
    const p = await page();
    expect(p.step()).toBe('Step 1 of 4: Choose the heater and the method');
    p.click(p.q('heater-next'));
    expect(p.q<HTMLInputElement>('heater-target')!.value).toBe('210');
    const fan = p.q<HTMLSelectElement>('heater-fan')!;
    expect([...fan.options].map((o) => o.value)).toEqual(['', 'part']);
    fan.value = 'part';
    fan.dispatchEvent(new Event('change', { bubbles: true }));
    flushSync();
    p.click(p.q('heater-start'));
    expect(p.sent('heater.calibrate')).toEqual([]);
    expect(p.text('heater-ask-text')).toMatch(/Calibrate hotend \(Model\) at 210 °C\?.*Fan part/);
    p.click(p.q('heater-ask-yes'));
    p.click(p.q('heater-start'));
    expect(p.sent('heater.calibrate').map((r) => r.params)).toEqual([{ heater: 'hotend', target: 210, method: 'model', fan: 'part' }]);
  });

  it('PID offers no fan; a target over the limit is not sent', async () => {
    const p = await page();
    p.click(p.q('heater-plate'));
    p.click(p.q('method-pid'));
    p.click(p.q('heater-next'));
    expect(p.q('heater-fan')).toBeNull();
    const t = p.q<HTMLInputElement>('heater-target')!;
    expect(t.value).toBe('60');
    t.value = '150';
    t.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    expect(p.text('heater-why')).toContain('110');
    expect(p.q<HTMLButtonElement>('heater-start')!.disabled).toBe(true);
    t.value = '100';
    t.dispatchEvent(new Event('input', { bubbles: true }));
    flushSync();
    await start(p);
    expect(p.sent('heater.calibrate').map((r) => r.params)).toEqual([{ heater: 'plate', target: 100, method: 'pid' }]);
  });

  it('a run, from any client or after a reload: its phases and one stop', async () => {
    const p = await page(run);
    expect(p.step()).toBe('Step 3 of 4: Calibrate');
    event(p, 'heater-calibrate: heating to 210.0 °C', 'heater-calibrate');
    await p.flush();
    expect(p.text('heater-progress')).toBe('heating to 210.0 °C');
    expect(p.text('heater-now')).toContain('80');
    p.click(p.q('heater-stop'));
    expect(p.sent('machine.abort').length).toBe(1);
    // It ends without a result.
    event(p, 'heater-calibrate: ended: aborted', 'heater-calibrate');
    await p.set(idle);
    await p.settle(LAST([{ error: 'aborted' }]));
    expect(p.step()).toBe('Step 4 of 4: Result');
    expect(p.text('heater-error')).toContain('aborted');
    expect(p.q('config-heater')).toBeNull();
  });

  it('after a reload the PID result shows, saved, with the other gains one press away', async () => {
    const p = await page({}, LAST([{ result: PID, gains: 'standard' }]));
    expect(p.step()).toBe('Step 4 of 4: Result');
    expect(p.text('heater-saved')).toContain('/etc/kiseki/p.saved-data.kdl');
    expect(p.text('heater-pid')).toContain('kp 0.1673');
    expect(p.q('config-heater')).toBeNull();
    expect(p.q<HTMLButtonElement>('heater-apply-standard')!.disabled).toBe(true);
    p.click(p.q('heater-apply-aggressive'));
    p.click(p.q('heater-apply-aggressive'));
    expect(p.sent('heater.apply').map((r) => r.params)).toEqual([{ heater: 'hotend', gains: 'aggressive' }]);
    p.s.answer('heater.apply', { heater: 'hotend', gains: 'aggressive', pid: PID.pid!.ziegler_nichols, config_text: '', saved: '/x', output: [] });
    await p.settle(LAST([{ result: PID, gains: 'aggressive' }]));
    expect(p.text('heater-saved')).toContain('more aggressive gains');
    expect(p.text('heater-pid')).toContain('kp 0.2208');
    // The same button now says so: a slow second press undoes nothing.
    expect(p.text('heater-apply-aggressive')).toBe('More aggressive gains: in use');
    expect(p.q<HTMLButtonElement>('heater-apply-aggressive')!.disabled).toBe(true);
    expect(p.text('heater-apply-standard')).toBe('Use the standard gains');
  });

  it('a result that was not saved offers both sets', async () => {
    const p = await page({}, LAST([{ result: { ...PID, saved: null, not_saved: 'disk full' } as never }]));
    expect(['standard', 'aggressive'].map((g) => p.q<HTMLButtonElement>(`heater-apply-${g}`)!.disabled)).toEqual([false, false]);
  });

  it('the other gains wait while the heater is on, and are not offered for a cleared or failed run', async () => {
    let p = await page({ 'heaters.hotend': heater({ target: 200 }) }, LAST([{ result: PID, gains: 'standard' }]));
    expect(p.q<HTMLButtonElement>('heater-apply-aggressive')!.disabled).toBe(true);
    expect(p.target.textContent).toContain('turn it off first');
    cleanup();
    p = await page({}, LAST([{ result: PID, error: 'aborted' }]));
    expect(p.q('heater-apply-aggressive')).toBeNull();
    // An aborted run is not ticked.
    expect(p.q('steps')!.textContent).toContain('✗Calibrate: gave no result');
    cleanup();
    // Cleared: nothing to land on, so the choice.
    p = await page({}, LAST([{ result: PID, cleared: true }]));
    expect(p.step()).toContain('Step 1');
  });

  it('a model result: its figures; again goes back to the choice', async () => {
    const p = await page({}, LAST([{ result: MODEL }]));
    for (const t of ['607', '230', '1.7', '51', '0.039']) expect(p.text('heater-model')).toContain(t);
    expect(p.q('heater-apply')).toBeNull();
    p.click(p.q('heater-again'));
    expect(p.step()).toContain('Step 1');
  });

  it('not saved: the reason and the config text', async () => {
    const p = await page({}, LAST([{ result: { ...MODEL, saved: undefined, not_saved: 'the disk is full' } }]));
    expect(p.text('heater-not-saved')).toContain('the disk is full');
    expect(p.q<HTMLTextAreaElement>('config-heater')!.value).toBe(MODEL.config_text);
    expect(p.q('heater-saved')).toBeNull();
  });

  it('an older daemon: no heater.last, no saved, and PID came back as a model: all said', async () => {
    const p = await page({}, null);
    p.click(p.q('method-pid'));
    p.click(p.q('heater-next'));
    await start(p);
    await p.set(run);
    p.s.answer('heater.calibrate', { ...MODEL, saved: undefined });
    await p.set(idle);
    await p.settle(null);
    expect(p.step()).toBe('Step 4 of 4: Result');
    expect(p.text('heater-old')).toContain('does not know the PID method');
    expect(p.text('heater-unsaved')).toContain('saves nothing');
    expect(p.q('config-heater')).not.toBeNull();
    expect(p.q('heater-apply')).toBeNull();
  });

  it('a refusal before the run shows as it comes and starts nothing again', async () => {
    const p = await page();
    p.click(p.q('heater-next'));
    await start(p);
    p.s.refuse('heater.calibrate', 'refused', 'calibration needs a steady reading to start from');
    await p.settle();
    expect(p.step()).toContain('Step 2');
    expect(p.text('heater-failure')).toContain('needs a steady reading');
    expect(p.sent('heater.calibrate').length).toBe(1);
  });
});

describe('load cell', () => {
  const lc = (over: Objs = {}) => {
    location.hash = '#/calibrate?section=load-cell';
    return page({ 'probes.nozzle': LOAD_CELL, toolhead: toolhead(false), ...over });
  };
  const DONE = ['delay error +18.90 ms: saved to p.saved-data.kdl and in force', 'home Z again'];

  it('reads first; the reading never holds back homing', async () => {
    const p = await lc();
    expect(p.step()).toBe('Step 1 of 4: Check the reading');
    p.click(p.q('lc-read-first'));
    expect(p.sent('gcode.run').map((r) => r.params)).toEqual([{ line: 'LOAD_CELL_READ' }]);
    await p.set({ daemon: daemon({ queue_running: 'gcode.run' }) });
    expect(p.q('lc-reading')).not.toBeNull();
    row(p, 'LOAD_CELL_READ', ['raw: mean -200025.3, spread 594 counts']);
    p.s.answer('gcode.run', { output: [] });
    await p.set({ daemon: daemon() });
    expect(p.step()).toBe('Step 2 of 4: Home all axes');
    expect(p.text('lc-read')).toContain('spread 594');
    p.click(p.q('lc-home'));
    expect(p.sent('machine.home').map((r) => r.params)).toEqual([{ axes: [] }]);
    cleanup();
    // Homed without a reading (or skipped): on to the delay.
    expect((await lc({ toolhead: toolhead(true) })).step()).toBe('Step 3 of 4: Measure the delay');
  });

  it('measuring asks first, runs with a stop, then Z is homed again', async () => {
    const p = await lc({ toolhead: toolhead(true) });
    p.click(p.q('lc-measure'));
    expect(p.sent('gcode.run')).toEqual([]);
    expect(p.text('lc-ask-text')).toContain('touches the bed several times');
    p.click(p.q('lc-ask-yes'));
    expect(p.sent('gcode.run').map((r) => r.params)).toEqual([{ line: 'LOAD_CELL_CALIBRATE_DELAY' }]);
    await p.set({ daemon: daemon({ queue_running: 'gcode.run' }) });
    expect(p.text('lc-stop-delay')).toBe('Stop (halts the printer)');
    expect(p.text('lc-stop-after')).toContain('Recover');
    p.click(p.q('lc-stop-delay'));
    expect(p.sent('machine.abort').length).toBe(1);
    row(p, 'LOAD_CELL_CALIBRATE_DELAY', DONE);
    p.s.answer('gcode.run', { output: DONE });
    await p.set({ daemon: daemon(), toolhead: v({ ...ALL.toolhead, homed: { x: true, y: true, z: false } }) });
    expect(p.step()).toBe('Step 4 of 4: Home Z again');
    expect(p.text('lc-result')).toContain('18.90');
    p.click(p.q('lc-home-z'));
    expect(p.sent('machine.home').map((r) => r.params)).toEqual([{ axes: ['z'] }]);
    p.s.answer('machine.home', { output: [] });
    await p.set({ toolhead: toolhead(true) });
    expect(p.q('lc-done')).not.toBeNull();
  });

  it('a reload lands on the same step from the replayed console; a failure is shown', async () => {
    let p = await lc({ toolhead: toolhead(false) });
    row(p, 'LOAD_CELL_CALIBRATE_DELAY', DONE);
    await p.flush();
    expect(p.step()).toContain('Step 4');
    cleanup();
    p = await lc({ toolhead: toolhead(true) });
    row(p, 'LOAD_CELL_CALIBRATE_DELAY', [], { code: 'refused', message: 'the touches differ too much' } as never);
    await p.flush();
    expect(p.step()).toContain('Step 3');
    expect(p.text('lc-error')).toContain('differ too much');
  });

  it('the delay needs Z to home on the load cell', async () => {
    const p = await lc({ toolhead: toolhead(true), 'probes.nozzle': v({ kind: 'load_cell', offset: { x: 0, y: 0 }, z_endstop: false }) });
    expect(p.q<HTMLButtonElement>('lc-measure')!.disabled).toBe(true);
    expect(p.text('lc-why')).toContain('Z does not home on the load cell');
  });
});

describe('bed mesh', () => {
  const mesh = (over: Objs = {}) => {
    location.hash = '#/calibrate?section=bed-mesh';
    return page(over);
  };

  it('home, level (can be skipped), measure; each asks as in the panel', async () => {
    const p = await mesh({ toolhead: toolhead(false) });
    expect(p.step()).toBe('Step 1 of 4: Home all axes');
    p.click(p.q('mesh-home'));
    expect(p.sent('machine.home').length).toBe(1);
    p.s.answer('machine.home', { output: [] });
    await p.set({ toolhead: toolhead(true) });
    expect(p.step()).toBe('Step 2 of 4: Level Z');
    expect(p.text('mesh-measure')).toContain('Skip');
    p.click(p.q('mesh-tilt'));
    expect(p.sent('gcode.run')).toEqual([]);
    p.click(p.q('mesh-ask-tilt-yes'));
    expect(p.sent('gcode.run').map((r) => r.params)).toEqual([{ line: 'Z_TILT_ADJUST' }]);
    row(p, 'Z_TILT_ADJUST', ['done']);
    p.s.answer('gcode.run', { output: ['done'] });
    await p.flush();
    expect(p.step()).toBe('Step 3 of 4: Measure');
  });

  it('a quad gantry: the same step levels with its own command', async () => {
    const p = await mesh({ capabilities: v(CAPS_GANTRY) });
    expect(p.step()).toBe('Step 2 of 4: Level Z');
    expect(document.body.textContent).toContain('level the gantry');
    p.click(p.q('mesh-tilt'));
    p.click(p.q('mesh-ask-tilt-yes'));
    expect(p.sent('gcode.run').map((r) => r.params)).toEqual([{ line: 'QUAD_GANTRY_LEVEL' }]);
    row(p, 'QUAD_GANTRY_LEVEL', ['done']);
    p.s.answer('gcode.run', { output: ['done'] });
    await p.flush();
    expect(p.step()).toBe('Step 3 of 4: Measure');
  });

  it('a quad gantry another client levels: the step, its progress and a stop', async () => {
    const p = await mesh({ capabilities: v(CAPS_GANTRY), daemon: daemon({ queue_running: 'gcode.run' }) });
    event(p, 'quad-gantry-level: quad-gantry-level: correction 1: z +0.1 mm', 'quad-gantry-level', 70);
    await p.flush();
    expect(p.step()).toContain('Level Z');
    expect(p.text('mesh-progress')).toBe('correction 1: z +0.1 mm');
    expect(p.text('mesh-stop')).toBe('Stop (halts the printer)');
  });

  it('without z-tilt there is no levelling step', async () => {
    const p = await mesh({ capabilities: v({ ...CAPS_ALL, z_tilt: { available: false, reason: 'the config has no `z-tilt`' } }) });
    expect(p.step()).toBe('Step 2 of 3: Measure');
  });

  it('a mesh held shows first, with measure again and clear', async () => {
    const p = await mesh({ mesh: ALL.mesh });
    expect(p.step()).toBe('Step 4 of 4: The mesh');
    expect(p.q('mesh-grid')).not.toBeNull();
    expect(p.text('mesh-measure')).toContain('Measure again');
    p.click(p.q('mesh-clear'));
    expect(p.sent('gcode.run').map((r) => r.params)).toEqual([{ line: 'BED_MESH_CLEAR' }]);
  });

  it('a mesh another client measures: its progress and a stop', async () => {
    const p = await mesh({ daemon: daemon({ queue_running: 'gcode.run' }) });
    event(p, 'bed-mesh: point 3 of 25', 'bed-mesh', 70);
    await p.flush();
    expect(p.step()).toBe('Step 3 of 4: Measure');
    expect(p.text('mesh-progress')).toContain('point 3 of 25');
    expect(p.text('mesh-stop')).toBe('Stop (halts the printer)');
    expect(p.text('mesh-stop-after')).toContain('home again');
    p.click(p.q('mesh-stop'));
    expect(p.sent('machine.abort').length).toBe(1);
  });
});

/** The daemon's refusal, as the fixture of `kiseki-api` has it. */
const ON_BED = fixture.response.error;
const refuse = (r: Rig, method: string) => r.s.push({ id: r.s.last(method).id, error: ON_BED });
const homedZ = (r: Rig, t_s: number) => r.s.push({ topic: 'event', data: { seq: seq++, t_s, level: 'info', message: 'z homed', progress: null, nozzle_on_bed: false, motors: { change: 'homed', axis: 'z', motors: [] } } });

describe('the nozzle may be resting on the bed', () => {
  const lc = (h = false, over: Objs = {}) => {
    location.hash = '#/calibrate?section=load-cell';
    return page({ 'probes.nozzle': LOAD_CELL, toolhead: toolhead(h), 'calibration.eddy': eddy({}), ...over });
  };
  /** Home all pressed in the load cell tool and refused. */
  async function refused() {
    const p = await lc();
    row(p, 'LOAD_CELL_READ', ['raw: mean 1, spread 2 counts']);
    await p.flush();
    expect(p.q('lc-home')!.classList.contains('primary')).toBe(true);
    p.click(p.q('lc-home'));
    refuse(p, 'machine.home');
    await p.flush();
    return p;
  }

  it('the refusal stays, the lift is first, homing asks and says so', async () => {
    const p = await refused();
    expect(p.text('on-bed-text')).toBe(ON_BED.message);
    for (const f of p.app.failures) p.app.dismiss(f);
    await p.flush();
    expect(p.q('on-bed')).not.toBeNull();
    expect([...p.target.querySelectorAll('.btn.primary')].map((b) => b.textContent)).toEqual(['Lift Z 2 mm…']);
    p.click(p.q('lc-home'));
    expect(p.sent('machine.home').length).toBe(1);
    expect(p.text('lc-ask-home-text')).toContain('lift Z first');
    p.click(p.q('lc-ask-home-yes'));
    expect(p.sent('machine.home').map((r) => r.params)).toEqual([{ axes: [] }, { axes: [] }]);
  });

  it('the lift asks, goes up only, and clears it', async () => {
    const p = await refused();
    p.click(p.q('on-bed-lift'));
    expect(p.sent('machine.force_move')).toEqual([]);
    expect(p.text('on-bed-ask-text')).toContain('Z moves up only');
    p.click(p.q('on-bed-ask-yes'));
    expect(p.sent('machine.force_move').map((r) => r.params)).toEqual([{ z: 2 }]);
    // Until the answer nothing brings Z down.
    expect(p.q<HTMLButtonElement>('lc-home')!.disabled).toBe(true);
    p.s.answer('machine.force_move', { output: [] });
    await p.flush();
    expect(p.q('on-bed')).toBeNull();
    p.click(p.q('lc-home'));
    expect(p.sent('machine.home').length).toBe(2);
  });

  it('a refused lift leaves it; Z homed clears it, but not an older homing', async () => {
    const p = await refused();
    p.click(p.q('on-bed-lift'));
    p.click(p.q('on-bed-ask-yes'));
    p.s.refuse('machine.force_move', 'refused', 'no');
    homedZ(p, 10);
    await p.flush();
    expect(p.q('on-bed')).not.toBeNull();
    homedZ(p, 90);
    await p.flush();
    expect(p.q('on-bed')).toBeNull();
  });

  it('survives a reload; cleared, it stays cleared when the log is replayed', async () => {
    await refused();
    cleanup();
    let p = await lc();
    expect(p.text('on-bed-text')).toBe(ON_BED.message);
    p.click(p.q('on-bed-lift'));
    row(p, 'G28', [], ON_BED as never, 95);
    await p.flush();
    p.click(p.q('on-bed-ask-yes'));
    p.s.answer('machine.force_move', { output: [] });
    await p.flush();
    cleanup();
    p = await lc();
    row(p, 'G28', [], ON_BED as never, 95);
    await p.flush();
    expect(p.q('on-bed')).toBeNull();
  });

  it("another client's line and a job's end count; a replay in any order gives the same", async () => {
    let p = await lc();
    row(p, 'HOME_IT', [], ON_BED as never, 70);
    await p.flush();
    expect(p.q('on-bed')).not.toBeNull();
    cleanup();
    sessionStorage.clear();
    p = await lc();
    homedZ(p, 80);
    row(p, 'HOME_IT', [], ON_BED as never, 70);
    await p.flush();
    expect(p.q('on-bed')).toBeNull();
    p.s.push({ topic: 'event', data: { ...fixture.notifications.event.data, seq: seq++, t_s: 90, motors: null, progress: null } });
    await p.flush();
    expect(p.q('on-bed')).not.toBeNull();
  });

  it('every tool that can bring Z down shows it and asks; the heaters do not', async () => {
    const p = await refused();
    for (const [tool, there] of [['heaters', false], ['eddy-probe', true], ['bed-mesh', true], ['input-shaper', true]] as const) {
      await p.go(`tool-${tool}`);
      expect(p.q('on-bed') !== null, tool).toBe(there);
    }
  });

  it('the bed mesh and the delay say it in their questions', async () => {
    const p = await refused();
    await p.go('tool-bed-mesh');
    p.click(p.q('mesh-home'));
    expect(p.sent('machine.home').length).toBe(1);
    expect(p.text('mesh-ask-home-text')).toContain('lift Z first');
    await p.set({ toolhead: toolhead(true) });
    p.click(p.q('mesh-tilt'));
    expect(p.text('mesh-ask-tilt-text')).toContain('lift Z first');
    await p.go('tool-load-cell');
    p.click(p.q('lc-measure'));
    expect(p.text('lc-ask-text')).toContain('lift Z first');
  });

  it('the eddy probe asks before it homes Z', async () => {
    location.hash = '#/calibrate?section=eddy-probe';
    const p = await page({ 'calibration.eddy': eddy({ last_result: (ALL['calibration.eddy'] as { last_result?: unknown }).last_result }), toolhead: v({ ...ALL.toolhead, homed: { x: true, y: true, z: false } }) });
    p.click(p.q('home-z'));
    refuse(p, 'machine.home');
    await p.flush();
    p.click(p.q('home-z'));
    expect(p.sent('machine.home').length).toBe(1);
    p.click(p.q('eddy-ask-home-yes'));
    expect(p.sent('machine.home').at(-1)!.params).toEqual({ axes: ['z'] });
  });
});

describe('what a press can start', () => {
  afterEach(() => {
    askGuard.ms = 0;
  });

  it('the second click of a double click does nothing in the card the first one brought', async () => {
    location.hash = '#/calibrate?section=eddy-probe';
    const xy = { toolhead: v({ ...ALL.toolhead, homed: { x: true, y: true, z: false } }) };
    const p = await page({ 'calibration.eddy': eddy({}), ...xy });
    p.click(p.q('start'));
    askGuard.ms = 60;
    p.s.answer('eddy.start', { session: 77 });
    await p.set({ 'calibration.eddy': eddy({ session: session() }) });
    expect(p.step()).toContain('Lower the nozzle');
    const down = p.q('z-down')!.querySelector('button');
    p.click(down);
    expect(p.sent('machine.force_move')).toEqual([]);
    await new Promise((r) => setTimeout(r, 80));
    p.click(down);
    expect(p.sent('machine.force_move').length).toBe(1);
  });

  it('a step change moves the focus to the new title and is announced', async () => {
    const p = await page();
    expect(p.text('step-said')).toBe('');
    p.q('heater-next')!.focus();
    await p.go('heater-next');
    expect(document.activeElement).toBe(p.q('step-title'));
    expect(p.text('step-said')).toBe('Step 2 of 4: Set the target');
    // The focus elsewhere is left alone.
    p.q('tool-heaters')!.focus();
    await p.go('heater-back');
    expect(document.activeElement).toBe(p.q('tool-heaters'));
  });

  it('each kind of run says what its stop does', async () => {
    const p = await page({ 'probes.nozzle': LOAD_CELL });
    const at = async (d: Record<string, ObjectValue>, line?: string) => {
      await p.set(d);
      const r = runningTool(p.app.objs, { events: [], console: [], lines: line ? [line] : [] })!;
      return [r.tool, stopText(r).label];
    };
    const run = (m: string) => ({ daemon: daemon({ queue_running: m }) });
    const HALTS = 'Stop (halts the printer)';
    expect(await at(run('heater.calibrate'))).toEqual(['heaters', 'Stop']);
    expect(await at(run('resonance.measure'))).toEqual(['input-shaper', 'Stop']);
    expect(await at(run('gcode.run'), 'LOAD_CELL_READ')).toEqual(['load-cell', 'Stop']);
    expect(await at(run('gcode.run'), 'LOAD_CELL_CALIBRATE_DELAY')).toEqual(['load-cell', HALTS]);
    expect(await at(run('gcode.run'), 'BED_MESH_CALIBRATE')).toEqual(['bed-mesh', HALTS]);
    expect(await at(run('gcode.run'), 'Z_TILT_ADJUST')).toEqual(['bed-mesh', HALTS]);
    expect(await at(run('gcode.run'), 'QUAD_GANTRY_LEVEL TOLERANCE=0.05')).toEqual(['bed-mesh', HALTS]);
    expect(await at({ 'calibration.eddy': eddy({ session: session('sweeping') }) })).toEqual(['eddy-probe', HALTS]);
    expect(await at({ 'calibration.eddy': eddy({ session: session() }) })).toEqual(['eddy-probe', 'Abort']);
  });

  it('a G-code line of no tool says nothing on any tool; the reason is a tooltip', async () => {
    const button = { heaters: 'heater-next', 'load-cell': 'lc-read-first', 'bed-mesh': 'mesh-home', 'input-shaper': 'home-x' };
    for (const [id, b] of Object.entries(button)) {
      location.hash = `#/calibrate?section=${id}`;
      const p = await page({ 'probes.nozzle': LOAD_CELL, toolhead: toolhead(false) });
      await p.set({ daemon: daemon({ queue_running: 'gcode.run' }) });
      expect(runningTool(p.app.objs, { events: [], console: [], lines: [] })).toBeNull();
      expect(p.q('elsewhere'), id).toBeNull();
      expect(p.q('calibration')!.textContent, id).not.toMatch(/gcode\.run|G-code command/);
      // Choosing a heater starts nothing: it waits for nothing.
      if (id !== 'heaters') expect(p.q(b)!.title, id).toBe('gcode.run is running');
      cleanup();
    }
  });
});

describe('load cell: what counts as a result', () => {
  const lc = (over: Objs = {}) => {
    location.hash = '#/calibrate?section=load-cell';
    return page({ 'probes.nozzle': LOAD_CELL, toolhead: toolhead(false), ...over });
  };
  // `format_load_cell_read`: one output of several lines.
  const READ = (failed: number, raw: string) => `load cell \`nozzle\`: 800 readings in 10.0 s, 80 SPS configured, ${failed} failed, 0 dropped\n${raw}\nfailed: no-data-ready ${failed}`;

  it('a reading that failed keeps the step; homing stays possible', async () => {
    const p = await lc();
    for (const bad of [READ(800, 'raw: no good reading'), READ(3, 'raw: mean 5, spread 9 counts')]) {
      row(p, 'LOAD_CELL_READ', [bad]);
      await p.flush();
      expect(p.step()).toBe('Step 1 of 4: Check the reading');
      expect(p.text('lc-read-bad')).toContain('Check the wiring');
      expect(p.text('lc-read-first')).toBe('Read again');
      expect(p.q('lc-home')!.classList.contains('primary')).toBe(false);
    }
    row(p, 'LOAD_CELL_READ', [READ(0, 'raw: mean 5, spread 9 counts')]);
    await p.flush();
    expect(p.step()).toContain('Step 2');
  });

  it('homed again after the delay, then the motors off: back to homing, the result folded', async () => {
    const p = await lc();
    row(p, 'LOAD_CELL_CALIBRATE_DELAY', ['delay error +18.90 ms'], null, 60);
    await p.flush();
    expect(p.step()).toContain('Step 4');
    homedZ(p, 70);
    await p.set({ toolhead: toolhead(true) });
    expect(p.q('lc-done')).not.toBeNull();
    // Something else runs: the line does not come and go with it.
    await p.set({ daemon: daemon({ queue_running: 'gcode.run' }) });
    expect(p.q('lc-done')).not.toBeNull();
    await p.set({ daemon: daemon(), toolhead: toolhead(false) });
    expect(p.step()).toBe('Step 2 of 4: Home all axes');
    expect(p.q('lc-result')!.closest('details')!.open).toBe(false);
  });

  it('nothing homed is not ticked as homed', async () => {
    const p = await lc({ 'calibration.eddy': eddy({}) });
    await p.go('tool-bed-mesh');
    await p.set({ mesh: ALL.mesh });
    expect(p.step()).toBe('Step 4 of 4: The mesh');
    expect(p.q('steps')!.textContent).not.toContain('✓Home all axes');
  });

  it('no machine yet: waits, and does not say that there is no load cell', async () => {
    const p = await lc({ machine: v({ ...ALL.machine, state: null }) });
    expect(p.text('missing')).toContain('Waiting for the printer');
    expect(p.q('steps')).toBeNull();
    await p.set({ machine: v({ ...ALL.machine, state: 'ready' }) });
    expect(p.open()).toBe('Load cell');
    expect(p.q('missing')).toBeNull();
  });
});
