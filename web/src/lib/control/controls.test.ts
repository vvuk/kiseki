// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { SUMMARIES, type MacroInfo, type Summary } from '../api/types';
import { allOffBlocked, enabled, excludeReasons, fanPercent, jogWhy, liveSummary, machineReasons, macroLine, reasons, stateWhy, type StateSource } from './controls';

describe('control enable rules', () => {
  it('enables reload as the daemon takes it, while connecting too', () => {
    for (const s of ['config-error', 'no-device', 'connecting', 'idle', 'faulted', 'shutdown'] as const) expect(machineReasons(null, s, null, 0).reload).toBeNull();
    expect(machineReasons(null, 'printing', null, 0).reload).toBe('Not during a job (printing): cancel it first');
    // Reconnect is still refused while connecting.
    expect(machineReasons(null, 'connecting', null, 0).reconnect).toBe('Not while connecting');
  });

  it('follow the daemon summary (front-door proposal section 5)', () => {
    const row = (s: Summary | null) => {
      const e = enabled(s);
      return [e.move, e.heat, e.allOff, e.print, e.macros];
    };
    expect(row('idle')).toEqual([true, true, true, true, true]);
    expect(row('printing')).toEqual([false, true, false, false, true]);
    expect(row('paused')).toEqual([false, true, false, false, true]);
    // An emergency stop latches as faulted: nothing (a fault turned every
    // heater off).
    expect(row('faulted')).toEqual([false, false, false, false, false]);
    for (const s of ['no-device', 'config-error', 'connecting', 'shutdown'] as const) expect(row(s)).toEqual([false, false, false, false, false]);
    // No state yet, or the connection is not open.
    expect(row(null)).toEqual([false, false, false, false, false]);
    // Every summary has a rule.
    for (const s of SUMMARIES) expect(row(s)).toHaveLength(5);
  });

  it('enables all off only while the printer is idle (user decision 2026-12-07)', () => {
    expect(allOffBlocked('idle', null, false)).toBeNull();
    expect(allOffBlocked('idle', '', false)).toBeNull();
    expect(allOffBlocked('idle', 'machine.home', false)).toContain('machine.home is running');
    expect(allOffBlocked('idle', 'heater.calibrate', false)).toContain('heater.calibrate is running');
    expect(allOffBlocked('idle', null, true)).toContain('eddy calibration session');
    expect(allOffBlocked('printing', null, false)).toContain('a job is printing');
    expect(allOffBlocked('paused', null, false)).toContain('a job is paused');
    expect(allOffBlocked('faulted', null, false)).toContain('faulted');
    expect(allOffBlocked('no-device', null, false)).not.toBeNull();
    expect(allOffBlocked(null, null, false)).not.toBeNull();
  });

  it('puts a fan slider back on the duty the fan has', () => {
    expect(fanPercent(0.35)).toBe(35);
    expect(fanPercent(0.004)).toBe(0);
    expect(fanPercent(1)).toBe(100);
    expect(fanPercent(null)).toBe(0);
    expect(fanPercent(undefined)).toBe(0);
  });
});

describe('the reasons table', () => {
  it('gives every control its reason per summary', () => {
    const idle = reasons(null, 'idle');
    expect([idle.move, idle.heat, idle.factors, idle.offset, idle.tuneLine]).toEqual([null, null, null, null, null]);
    const p = reasons(null, 'printing', 'running');
    expect(p.move).toMatch(/^Not during a job \(printing\)/);
    expect(p.tuneLine).toMatch(/^Refused during a job \(printing\)/);
    expect([p.heat, p.factors, p.offset, p.pause, p.cancel]).toEqual([null, null, null, null, null]);
    expect(p.resume).toBe('The job is running, not paused');
    const paused = reasons(null, 'paused', 'paused');
    expect([paused.pause, paused.resume, paused.cancel]).toEqual(['The job is paused', null, null]);
    const f = reasons(null, 'faulted');
    expect(f.move).toMatch(/faulted: Recover first/);
    expect(f.heat).toBe(f.move);
    expect(f.offset).toBeNull();
    expect(f.pause).toBe('No job is printing');
    expect(reasons('Not connected', 'idle').offset).toBe('Not connected');
    expect(reasons(null, null).heat).toBe('No state yet');
    for (const s of SUMMARIES) {
      const r = reasons(null, s);
      // A summary without a machine blocks the machine's controls.
      if (!['idle', 'printing', 'paused'].includes(s)) expect(r.heat, s).not.toBeNull();
      expect(enabled(s).heat).toBe(r.heat === null);
      expect(enabled(s).move).toBe(r.move === null);
    }
    expect(reasons(null, 'printing', 'cancelling').cancel).toBe('The job is cancelling');
    expect(reasons(null, 'idle', 'none').cancel).toBe('No job');
  });

  it('acts only on a live state: not connected, then not live, wins over the summary', () => {
    const src = (o: Partial<StateSource>): StateSource => ({ link: 'open', problem: null, panelsLive: true, staleWhy: null, ...o });
    expect(stateWhy(src({}))).toBeNull();
    expect(stateWhy(src({ link: 'reconnecting', panelsLive: false }))).toBe('Not connected');
    expect(stateWhy(src({ problem: 'API 3, page 2' }))).toBe('Not connected');
    expect(stateWhy(src({ panelsLive: false, staleWhy: 'waiting for the current values' }))).toBe('State not live: waiting for the current values');
    // The old idle summary held across a reconnect enables nothing.
    const stale = stateWhy(src({ panelsLive: false, staleWhy: 'waiting for the current values' }));
    const r = reasons(stale, 'idle', 'running');
    for (const k of ['move', 'heat', 'factors', 'offset', 'tuneLine', 'pause', 'resume', 'cancel'] as const) expect(r[k], k).toBe(stale);
    expect(liveSummary(src({ panelsLive: false }), 'idle')).toBeNull();
    expect(liveSummary(src({}), 'idle')).toBe('idle');
    expect(enabled(liveSummary(src({ panelsLive: false }), 'idle')).move).toBe(false);
  });

  it('jogs only a homed axis; E needs no homing', () => {
    const r = reasons(null, 'idle');
    const homed = { x: true, y: false, z: true };
    expect(jogWhy(r, 'x', homed)).toBeNull();
    expect(jogWhy(r, 'y', homed)).toBe('Y is not homed: home it first');
    expect(jogWhy(r, 'e', homed)).toBeNull();
    expect(jogWhy(r, 'x', null)).toBe('No toolhead: the printer serves none');
    expect(jogWhy(reasons(null, 'printing'), 'e', homed)).toMatch(/Not during a job/);
  });
});

describe('macro call line', () => {
  const m: MacroInfo = {
    name: 'PA_TOWER',
    description: '',
    visible: true,
    group: null,
    params: [
      { name: 'START', type: 'number', default: '0', min: null, max: null, required: false, description: null },
      { name: 'END', type: 'number', default: null, min: null, max: null, required: true, description: null },
      { name: 'FAST', type: 'bool', default: null, min: null, max: null, required: false, description: null },
      { name: 'T', type: 'string', default: null, min: null, max: null, required: false, description: null },
    ],
  };
  it('writes numbers and booleans bare, strings quoted, leaves out blanks', () => {
    expect(macroLine(m, { START: '', END: '0.06' })).toEqual({ line: 'PA_TOWER END=0.06' });
    expect(macroLine(m, { START: '0.01', END: '0.06', FAST: 'true', T: 'say "hi" \\ there' })).toEqual({
      line: 'PA_TOWER START=0.01 END=0.06 FAST=true T="say \\"hi\\" \\\\ there"',
    });
  });
  it('keeps a number within the parameter\'s min and max', () => {
    const b: MacroInfo = { ...m, params: [{ name: 'T', type: 'number', default: null, min: '0', max: '300', required: true, description: null }] };
    expect(macroLine(b, { T: '300' })).toEqual({ line: 'PA_TOWER T=300' });
    expect(macroLine(b, { T: '0' })).toEqual({ line: 'PA_TOWER T=0' });
    expect(macroLine(b, { T: '300.5' })).toEqual({ error: 'T: 300.5 is outside 0 to 300' });
    expect(macroLine(b, { T: '-1' })).toEqual({ error: 'T: -1 is outside 0 to 300' });
    const lo: MacroInfo = { ...m, params: [{ name: 'N', type: 'number', default: null, min: '1', max: null, required: false, description: null }] };
    expect(macroLine(lo, { N: '0' })).toEqual({ error: 'N: 0 is not at least 1' });
    expect(macroLine(lo, { N: '' })).toEqual({ line: 'PA_TOWER' });
  });
  it('refuses a missing required value and a wrong type', () => {
    expect(macroLine(m, {})).toEqual({ error: 'END is required' });
    expect(macroLine(m, { END: 'abc' })).toEqual({ error: 'END: "abc" is not a plain number (any number)' });
    // Read by numbers.ts: no hex, exponent, comma or Infinity.
    expect(macroLine(m, { END: '0x10' })).toHaveProperty('error');
    expect(macroLine(m, { END: '1e3' })).toHaveProperty('error');
    expect(macroLine(m, { END: 'Infinity' })).toHaveProperty('error');
    expect(macroLine(m, { END: '0,5' })).toEqual({ error: 'END: use a point for decimals (0.5), not a comma' });
    // A sign is allowed (the macro decides what it means); written as typed.
    expect(macroLine(m, { END: '-0.5' })).toEqual({ line: 'PA_TOWER END=-0.5' });
    expect(macroLine(m, { END: ' .5 ' })).toEqual({ line: 'PA_TOWER END=.5' });
    expect(macroLine(m, { END: '1', FAST: 'yes' })).toEqual({ error: 'FAST: true or false' });
  });
});

// Review finding 3: Objects' Exclude is gated like every control.
describe('excludeReasons', () => {
  it('names the state first, then the job, a request in flight, the last object', () => {
    expect(excludeReasons('State not live: waiting for the current values', 'running', false, 3)).toEqual(['State not live: waiting for the current values.']);
    expect(excludeReasons(null, 'running', false, 3)).toEqual([]);
    expect(excludeReasons('Not connected', 'cancelling', true, 1)).toHaveLength(4);
  });
});
