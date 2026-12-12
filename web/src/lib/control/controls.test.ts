// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { SUMMARIES, type MacroInfo, type Summary } from '../api/types';
import { allOffBlocked, enabled, fanPercent, macroLine } from './controls';

describe('control enable rules', () => {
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
  it('refuses a missing required value and a wrong type', () => {
    expect(macroLine(m, {})).toEqual({ error: 'END is required' });
    expect(macroLine(m, { END: 'abc' })).toEqual({ error: 'END: `abc` is not a number' });
    expect(macroLine(m, { END: '1', FAST: 'yes' })).toEqual({ error: 'FAST: true or false' });
  });
});
