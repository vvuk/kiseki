// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Toolhead panel: position and homed marks, the jog pad (one request
// per click, one jog at a time, homed axes only, locked with its reason
// during a job), home, extrude, and the advanced view's controls.
import { afterEach, describe, expect, it } from 'vitest';
import fixture from '../../api/fixture.json';
import { ALL } from '../../api/objects-testkit';
import { cleanup, panel, type } from './testkit.svelte';

afterEach(() => cleanup());
const idle = { daemon: { ...ALL.daemon, summary: 'idle', queue_running: null } };
const printing = { daemon: { ...ALL.daemon, summary: 'printing' } };
const answer = { output: [], machine: 'ready' };

describe('Toolhead panel', () => {
  it('shows the position with homed marks', async () => {
    const p = await panel('toolhead', idle);
    expect(p.text('pos-x')).toMatch(/x\s*1\.00/i);
    expect(p.text('pos-z')).toMatch(/3\.00/);
    expect(p.q('pos-x')!.querySelector('.dot.on')).not.toBeNull();
    expect(p.q('pos-z')!.querySelector('.dot.on')).toBeNull();
    expect(p.q('pad-lock')).toBeNull();
  });

  it('names the toolhead with its heater, part fan and extruder from its relations', async () => {
    // Names a hard-coded lookup would miss: heater `melt`, fan `blower`.
    const p = await panel('toolhead', {
      ...idle,
      toolhead: { ...ALL.toolhead, name: 'left', tool: 2, id: 'toolheads.t2', heater: 'heaters.melt', part_fan: 'fans.blower', extruder_steppers: ['steppers.feed'] },
      'heaters.melt': { ...ALL['heaters.bed'], temp: 201.5 },
      'heaters.hotend': { ...ALL['heaters.bed'], temp: 20 },
      'fans.blower': { ...ALL['fans.part'], duty: 0.5 },
    }, 'advanced');
    expect(p.text('th-name')).toMatch(/^left\s*\(T2\)/);
    expect(p.text('th-heater')).toMatch(/melt 201\.5/);
    expect(p.text('th-fan')).toMatch(/fan blower 50%/);
    expect(p.text('th-extruder')).toMatch(/extruder feed/);
    expect(p.target.textContent).toMatch(/Needs heater melt at its min-extrude-temp.*now 201\.5/);
  });

  it('an axis the config gives no homing has its Home button disabled with the reason; the others stay', async () => {
    const ax = (homing: string | null) => ({ min: 0, max: 250, homing });
    const cfg = (axes: object) => ({ ...idle, config: { ...ALL.config, axes } });
    const p = await panel('toolhead', cfg({ x: ax('switch'), y: ax('sensorless'), z: ax(null) }), 'advanced');
    expect(p.q<HTMLButtonElement>('home-z')!.disabled).toBe(true);
    expect(p.q('home-z')!.title).toBe('Z has no homing in the config');
    expect(p.q<HTMLButtonElement>('home-x')!.disabled).toBe(false);
    expect(p.q<HTMLButtonElement>('home-y')!.disabled).toBe(false);
    p.click(p.q('home-z'));
    expect(p.actions()).toEqual([]);
    // An older daemon states no homing at all: every axis is offered.
    const old = await panel('toolhead', cfg({ x: { min: 0, max: 250 }, y: { min: 0, max: 250 }, z: { min: 0, max: 250 } }), 'advanced');
    for (const a of ['x', 'y', 'z']) expect(old.q<HTMLButtonElement>(`home-${a}`)!.disabled).toBe(false);
  });

  it('says an unhomed axis with no homing has none in the config, not to home it; Home\'s description is not the lock', async () => {
    const ax = (homing: string | null) => ({ min: 0, max: 250, homing });
    const cfg = { ...idle, config: { ...ALL.config, axes: { x: ax('switch'), y: ax('switch'), z: ax(null) } } };
    const p = await panel('toolhead', cfg, 'advanced');
    expect(p.text('th-homed')).toBe('Z has no homing in the config');
    const locked = await panel('toolhead', { ...printing, config: cfg.config }, 'advanced');
    expect(locked.q('home-z')!.getAttribute('aria-describedby')).toBeNull();
    expect(locked.q('home-x')!.getAttribute('aria-describedby')).toBe(locked.q('th-lock')!.id);
  });

  it('names no toolhead the config does not declare', async () => {
    const p = await panel('toolhead', { ...idle, toolhead: { ...ALL.toolhead, name: null } });
    expect(p.q('th-name')).toBeNull();
  });

  it('renders with every object absent and before any snapshot', async () => {
    for (const view of ['basic', 'advanced'] as const) {
      const p = await panel('toolhead', {}, view, false);
      expect(p.q<HTMLButtonElement>('jog-x+')!.disabled).toBe(true);
      expect(p.q('jog-x+')!.title).toBe('State not live: waiting for the current values');
      expect(p.text('th-lock')).toBe('Locked: State not live: waiting for the current values');
      const q = await panel('toolhead', { toolhead: null, machine: null, config: null, daemon: null, 'heaters.bed': null }, view);
      expect(q.text('pos-x')).toMatch(/–/);
    }
  });

  it('jogs a homed axis by the step, one request per click and one jog at a time', async () => {
    const p = await panel('toolhead', idle);
    p.click(p.q('jog-y+'));
    expect(p.actions()).toEqual([{ method: 'machine.jog', params: { y: 1 } }]);
    // In flight: every jog waits (another panel's too: the app's busy).
    expect(p.q<HTMLButtonElement>('jog-x-')!.disabled).toBe(true);
    expect(p.q('jog-x-')!.title).toMatch(/one at a time/);
    p.click(p.q('jog-x-'));
    expect(p.sent('machine.jog')).toHaveLength(1);
    p.s.push({ id: p.sent('machine.jog')[0].id, result: answer });
    await p.flush();
    p.click(p.btn('10'));
    p.click(p.q('jog-x-'));
    expect(p.sent('machine.jog').at(-1)!.params).toEqual({ x: -10 });
    expect(p.sent('machine.jog')).toHaveLength(2);
  });

  it('keeps an unhomed axis disabled with the reason', async () => {
    const p = await panel('toolhead', idle);
    expect(p.q<HTMLButtonElement>('jog-z+')!.disabled).toBe(true);
    expect(p.q('jog-z+')!.title).toBe('Z is not homed: home it first');
  });

  it('locks the pad during a job, with the reason', async () => {
    const p = await panel('toolhead', printing);
    expect(p.text('pad-lock')).toBe('locked');
    expect(p.q('pad-lock')!.title).toBe('Unavailable while a job is running.');
    for (const id of ['jog-x+', 'jog-y-', 'pad-home', 'extrude', 'retract']) {
      expect(p.q<HTMLButtonElement>(id)!.disabled, id).toBe(true);
      expect(p.q(id)!.title, id).toBe('Unavailable while a job is running.');
    }
  });

  it('homes from the pad and extrudes and retracts', async () => {
    const p = await panel('toolhead', idle);
    p.click(p.q('pad-home'));
    expect(p.actions()).toEqual([{ method: 'machine.home', params: { axes: [] } }]);
    // A jog waits for the homing (and the reverse): it would queue behind it.
    expect(p.q<HTMLButtonElement>('extrude')!.disabled).toBe(true);
    expect(p.q('extrude')!.title).toBe('Homing is running');
    p.s.push({ id: p.sent('machine.home')[0].id, result: answer });
    await p.flush();
    p.click(p.q('extrude'));
    expect(p.sent('machine.jog').at(-1)!.params).toEqual({ e: 5 });
    p.s.push({ id: p.sent('machine.jog')[0].id, result: answer });
    await p.flush();
    p.click(p.q('retract'));
    expect(p.sent('machine.jog').at(-1)!.params).toEqual({ e: -5 });
  });

  it('advanced: limits, per-axis home, motors, jog speed, extruder, endstops, motors and mesh', async () => {
    const p = await panel('toolhead', idle, 'advanced');
    expect(p.text('pos-z')).toMatch(/-2 – 250/);
    p.click(p.q('home-x'));
    expect(p.actions()).toEqual([{ method: 'machine.home', params: { axes: ['x'] } }]);
    p.s.push({ id: p.sent('machine.home')[0].id, result: answer });
    await p.flush();
    p.click(p.q('motors-off'));
    expect(p.sent('machine.disable')).toHaveLength(1);
    type(p.q<HTMLInputElement>('jog-speed'), '120');
    p.click(p.q('jog-y+'));
    expect(p.sent('machine.jog').at(-1)!.params).toEqual({ y: 1, speed: 120 });
    p.s.push({ id: p.sent('machine.jog')[0].id, result: answer });
    await p.flush();
    type(p.q<HTMLInputElement>('e-len'), '12');
    type(p.q<HTMLInputElement>('e-speed'), '4');
    p.click(p.q('extrude'));
    expect(p.sent('machine.jog').at(-1)!.params).toEqual({ e: 12, speed: 4 });
    expect(p.target.textContent).toContain('min-extrude-temp');
    expect(p.text('endstops')).toBe('not read');
    p.click(p.q('endstops-read'));
    expect(p.sent('machine.endstops')).toHaveLength(1);
    p.s.push({ id: p.sent('machine.endstops')[0].id, result: fixture.results['machine.endstops'] });
    await p.flush();
    await p.flush();
    expect(p.text('endstops')).toMatch(/x (open|triggered)/);
    expect(p.target.textContent).toContain('10.00 · 11.00 · 12.000');
    expect(p.target.textContent).toContain('+0.050 mm');
  });
});

describe('Toolhead panel: fixes of the review (K-845)', () => {
  const homedZ = { ...idle, toolhead: { ...ALL.toolhead, homed: { x: true, y: true, z: true } } };

  it('Z+ moves the nozzle away from the bed (+step), Z- toward it (-step)', async () => {
    const p = await panel('toolhead', homedZ);
    p.click(p.q('jog-z+'));
    expect(p.actions()).toEqual([{ method: 'machine.jog', params: { z: 1 } }]);
    p.s.push({ id: p.sent('machine.jog')[0].id, result: answer });
    await p.flush();
    p.click(p.btn('0.1'));
    p.click(p.q('jog-z-'));
    expect(p.sent('machine.jog').at(-1)!.params).toEqual({ z: -0.1 });
  });

  // Every refused length sends nothing and says why; the field's value is
  // never replaced by 5 mm.
  for (const [raw, msg] of [
    ['abc', /not a plain number/],
    ['-5', /no minus sign/],
    ['0', /outside above 0 up to 100 mm/],
    ['5O', /not a plain number/],
    ['', /type a number/],
    ['1e3', /not a plain number/],
    ['0x10', /not a plain number/],
    ['101', /outside above 0 up to 100 mm/],
    ['5,5', /use a point/],
  ] as const) {
    it(`refuses the extruder length ${JSON.stringify(raw)}`, async () => {
      const p = await panel('toolhead', idle, 'advanced');
      type(p.q<HTMLInputElement>('e-len'), raw);
      for (const id of ['extrude', 'retract']) {
        expect(p.q<HTMLButtonElement>(id)!.disabled, id).toBe(true);
        expect(p.q(id)!.getAttribute('aria-describedby')).toBe(p.q('e-err')!.id);
      }
      expect(p.text('e-err')).toMatch(msg);
      expect(p.q('e-len')!.getAttribute('aria-invalid')).toBe('true');
      p.click(p.q('extrude'));
      expect(p.actions()).toEqual([]);
      // The basic view says it too.
      p.props.view = 'basic';
      await p.flush();
      expect(p.q<HTMLButtonElement>('extrude')!.disabled).toBe(true);
      expect(p.text('e-err')).toMatch(msg);
    });
  }

  it('shows the length on the advanced buttons and sends exactly it', async () => {
    const p = await panel('toolhead', idle, 'advanced');
    type(p.q<HTMLInputElement>('e-len'), '2.5');
    expect(p.text('retract')).toBe('Retract 2.5 mm');
    p.click(p.q('retract'));
    expect(p.actions()).toEqual([{ method: 'machine.jog', params: { e: -2.5 } }]);
  });

  for (const [field, raw] of [
    ['jog-speed', 'fast'],
    ['jog-speed', '0'],
    ['jog-speed', '501'],
    ['e-speed', '-1'],
    ['e-speed', '51'],
  ] as const) {
    it(`refuses ${field} ${JSON.stringify(raw)}: its moves are disabled, nothing sent`, async () => {
      const p = await panel('toolhead', homedZ, 'advanced');
      type(p.q<HTMLInputElement>(field), raw);
      const btn = field === 'jog-speed' ? 'jog-x+' : 'extrude';
      expect(p.q<HTMLButtonElement>(btn)!.disabled).toBe(true);
      p.click(p.q(btn));
      expect(p.actions()).toEqual([]);
      expect(p.target.querySelector('.fielderr')!.textContent).toMatch(field === 'jog-speed' ? /Jog speed/ : /Filament speed/);
    });
  }

  it('keeps the job reason for screen readers only; the disabled controls point at it', async () => {
    const p = await panel('toolhead', printing, 'advanced');
    const line = p.q('th-lock')!;
    expect(line.textContent).toBe('Unavailable while a job is running.');
    expect(line.className).toBe('sr-only');
    for (const el of [p.q('e-len')!, p.q('e-speed')!, ...p.target.querySelectorAll<HTMLElement>('.steps button')]) expect(el.title).toBe('Unavailable while a job is running.');
    for (const id of ['jog-x+', 'jog-z-', 'pad-home', 'home-all', 'motors-off', 'extrude']) expect(p.q(id)!.getAttribute('aria-describedby'), id).toBe(line.id);
  });

  it('says which axes are not homed, visibly; and no toolhead when there is none', async () => {
    const p = await panel('toolhead', idle);
    expect(p.text('th-homed')).toBe('Z not homed: home it to jog');
    expect(p.q('jog-z+')!.getAttribute('aria-describedby')).toBe(p.q('th-homed')!.id);
    const q = await panel('toolhead', { ...idle, toolhead: null });
    expect(q.text('th-homed')).toBe('No toolhead: the printer serves none');
    expect(q.q('jog-x+')!.title).toBe('No toolhead: the printer serves none');
  });

  it('gives two Toolhead panels distinct element ids', async () => {
    const a = await panel('toolhead', idle, 'advanced');
    const b = await panel('toolhead', idle, 'advanced');
    const ids = (r: typeof a) => [...r.target.querySelectorAll('[id]')].map((e) => e.id);
    expect(ids(a).filter((i) => ids(b).includes(i))).toEqual([]);
    expect(a.q('e-len')!.getAttribute('list')).not.toBe(b.q('e-len')!.getAttribute('list'));
  });

  it('the nozzle may rest on the bed: the lift is offered, homing Z asks, X does not', async () => {
    sessionStorage.clear();
    const p = await panel('toolhead', idle, 'advanced');
    p.click(p.q('pad-home'));
    p.s.push({ id: p.s.last('machine.home').id, error: fixture.response.error });
    await p.flush();
    expect(p.q('on-bed-lift')).not.toBeNull();
    for (const b of ['pad-home', 'home-all', 'home-z']) p.click(p.q(b));
    expect(p.sent('machine.home').length).toBe(1);
    expect(p.text('th-ask-home-text')).toContain('lift Z first');
    p.click(p.q('th-ask-home-yes'));
    expect(p.sent('machine.home').at(-1)!.params).toEqual({ axes: ['z'] });
    p.s.answer('machine.home', answer);
    await p.flush();
    p.click(p.q('home-x'));
    expect(p.sent('machine.home').at(-1)!.params).toEqual({ axes: ['x'] });
    sessionStorage.clear();
  });
});
