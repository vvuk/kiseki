// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The top bar's words: the state pill per summary, heater chips,
// devices, the time left.
import { describe, expect, it } from 'vitest';
import { Objects } from '../api/objects';
import { ALL } from '../api/objects-testkit';
import { SUMMARIES, type ObjectValue, type Summary } from '../api/types';
import { devices, heaterChips, heaterColor, jobDetail, noPrinter, pill, timeLeft, toolheadHeaters } from './status';

function objs(v: Record<string, ObjectValue>): Objects {
  return new Objects(1, 1, new Map(Object.entries(v)), Object.keys(v));
}
const daemon = (summary: Summary, over: Record<string, unknown> = {}) => ({ ...ALL.daemon, summary, queue_running: null, ...over }) as unknown as ObjectValue;
const job = (over: Record<string, unknown>) => ({ ...ALL.job, ...over }) as unknown as ObjectValue;

describe('pill', () => {
  it('names every summary', () => {
    const want: Record<Summary, [string, string]> = {
      idle: ['Idle', 'ok'],
      printing: ['Printing', 'ok'],
      paused: ['Paused', 'warn'],
      connecting: ['Bringing up', 'busy'],
      'no-device': ['No device', 'warn'],
      'config-error': ['Config error', 'fault'],
      faulted: ['Faulted', 'fault'],
      shutdown: ['Shut down', 'off'],
    };
    for (const s of SUMMARIES) {
      const p = pill('open', objs({ daemon: daemon(s) }), true);
      expect([p.label, p.tone], s).toEqual(want[s]);
    }
  });

  it('shows the job while printing or paused', () => {
    const o = objs({ daemon: daemon('printing'), job: job({ state: 'running', progress: 0.427, remaining_s: 5880 }) });
    expect(pill('open', o, true)).toEqual({ label: 'Printing', detail: '42% · 1h 38m left', tone: 'ok' });
    const p = objs({ daemon: daemon('paused'), job: job({ state: 'paused', progress: 0.5, remaining_s: null }) });
    expect(pill('open', p, true).detail).toBe('50%');
  });

  it('gives a fault its reason', () => {
    const o = objs({ daemon: daemon('faulted'), machine: { ...ALL.machine, reason: 'heater hotend: runaway' } as unknown as ObjectValue });
    expect(pill('open', o, true)).toEqual({ label: 'Faulted', detail: 'heater hotend: runaway', tone: 'fault' });
  });

  it('is busy, not idle, while a command runs without a job', () => {
    expect(pill('open', objs({ daemon: daemon('idle', { queue_running: 'G28' }) }), true)).toEqual({ label: 'Busy', detail: null, tone: 'busy' });
    expect(pill('open', objs({ daemon: daemon('idle') }), true)).toEqual({ label: 'Idle', detail: null, tone: 'ok' });
  });

  it('does not show stale state without the link', () => {
    const o = objs({ daemon: daemon('printing') });
    expect(pill('connecting', o, false)).toEqual({ label: 'Connecting', detail: null, tone: 'off' });
    expect(pill('reconnecting', o, false)).toEqual({ label: 'Disconnected', detail: 'reconnecting', tone: 'fault' });
    expect(pill('closed', o, false)).toEqual({ label: 'Not connected', detail: null, tone: 'off' });
    expect(pill('open', objs({}), false).label).toBe('Updating');
  });

  it('does not show the last state while the link is open but not live', () => {
    // A reconnect before its snapshot: the objects are the old connection's.
    const o = objs({ daemon: daemon('printing'), job: job({ state: 'running', progress: 0.42, remaining_s: 5880 }) });
    expect(pill('open', o, false)).toEqual({ label: 'Updating', detail: null, tone: 'off' });
    // A refused subscribe: state unknown, with the reason.
    expect(pill('open', o, false, 'busy: nope')).toEqual({ label: 'State unknown', detail: 'busy: nope', tone: 'warn' });
    // Live but without a daemon object: nothing to say yet.
    expect(pill('open', objs({}), true).label).toBe('Updating');
  });
});

describe('no printer (a recording)', () => {
  const rec = { type: 'monitor', mode: 'replay', status: 'playing', ended: false, session: 1, dropped: 0 } as const;
  it('a recording says so: pill, banner and the stop', () => {
    const n = noPrinter(rec);
    expect(n.pill).toEqual({ label: 'Recording', detail: 'playing', tone: 'off' });
    expect(n.banner).toMatch(/recording.*ks-printer replay.*no printer is connected/i);
    expect(n.stop).toMatch(/recording.*no printer to stop/i);
    expect(noPrinter({ ...rec, ended: true }).pill.detail).toBe('played to its end');
  });
});

describe('heaters and devices', () => {
  it('chips every heater with now and target', () => {
    const o = objs({
      'toolheads.t0': { ...ALL['toolheads.t0'], heater: 'heaters.hotend' } as unknown as ObjectValue,
      'heaters.hotend': { ...ALL['heaters.bed'], kind: null, temp: 244.83, target: 245 } as unknown as ObjectValue,
      'heaters.bed': { ...ALL['heaters.bed'], kind: null, temp: 24.6, target: 0 } as unknown as ObjectValue,
      'heaters.chamber': { ...ALL['heaters.bed'], kind: null, temp: null, target: null } as unknown as ObjectValue,
      'heaters.dryer': { ...ALL['heaters.bed'], kind: null, temp: 40, target: 50 } as unknown as ObjectValue,
    });
    expect(heaterChips(o)).toEqual([
      { name: 'hotend', now: '244.8', target: '245°', color: 'var(--heater-extruder)' },
      { name: 'bed', now: '24.6', target: null, color: 'var(--heater-bed)' },
      { name: 'chamber', now: '–', target: null, color: 'var(--heater-chamber)' },
      { name: 'dryer', now: '40.0', target: '50°', color: 'var(--ser-5)' },
    ]);
    expect(heaterColor('melt', 0, new Set(['melt']))).toBe('var(--heater-extruder)');
  });

  it('takes the extruder colour from the toolhead, not from a name', () => {
    // The toolhead's heater is `melt`; a heater named `hotend` that no
    // toolhead names is an ordinary heater.
    const o = objs({
      'toolheads.t0': { ...ALL['toolheads.t0'], heater: null, name: null } as unknown as ObjectValue,
      'toolheads.t2': { ...ALL['toolheads.t0'], id: 'toolheads.t2', tool: 2, name: 'left', heater: 'heaters.melt' } as unknown as ObjectValue,
      'heaters.melt': { ...ALL['heaters.bed'], kind: null, temp: 200, target: 200 } as unknown as ObjectValue,
      'heaters.hotend': { ...ALL['heaters.bed'], kind: null, temp: 30, target: 0 } as unknown as ObjectValue,
    });
    expect([...toolheadHeaters(o)]).toEqual(['melt']);
    expect(heaterChips(o).map((c) => [c.name, c.color])).toEqual([
      ['melt', 'var(--heater-extruder)'],
      ['hotend', 'var(--ser-3)'],
    ]);
    expect(heaterColor('nozzle', 0, new Set())).toBe('var(--ser-2)');
  });

  it("takes a heater's role from the kind the daemon states, and falls back without one", () => {
    // The names say nothing here: the kinds decide (`other`: none of the roles).
    const h = (kind: string | null) => ({ ...ALL['heaters.bed'], kind }) as unknown as ObjectValue;
    const o = objs({
      'toolheads.t0': { ...ALL['toolheads.t0'], heater: 'heaters.a' } as unknown as ObjectValue,
      'heaters.a': h('other'),
      'heaters.b': h('hotend'),
      'heaters.c': h('chamber'),
      'heaters.d': h('bed'),
      'heaters.bed': h(null),
    });
    expect(heaterChips(o).map((c) => [c.name, c.color])).toEqual([
      ['a', 'var(--ser-2)'],
      ['b', 'var(--heater-extruder)'],
      ['c', 'var(--heater-chamber)'],
      ['d', 'var(--heater-bed)'],
      ['bed', 'var(--heater-bed)'],
    ]);
  });

  it('counts the devices whose link works', () => {
    expect(devices(objs({}))).toBeNull();
    const dev = (link_failed: string | null) => ({ ...ALL['devices.main'], link_failed }) as unknown as ObjectValue;
    expect(devices(objs({ 'devices.main': dev(null), 'devices.toolhead': dev('timeout') }))).toEqual({ up: 1, total: 2, down: ['toolhead: timeout'] });
  });
});

describe('time', () => {
  it('reads as hours and minutes', () => {
    expect(timeLeft(5880)).toBe('1h 38m');
    expect(timeLeft(720)).toBe('12m');
    expect(timeLeft(40.4)).toBe('40s');
    expect(timeLeft(null)).toBeNull();
    expect(timeLeft(-1)).toBeNull();
    expect(jobDetail(null)).toBeNull();
    expect(jobDetail({ ...(ALL.job as object), state: 'none' } as never)).toBeNull();
  });
});
