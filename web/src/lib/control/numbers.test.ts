// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The one number parser of the printing panels: plain decimal only, the
// field's range, empty as the field says; never a silent default.
import { describe, expect, it } from 'vitest';
import { parseNum, rangeText, targetSpec, type NumSpec } from './numbers';

const LEN: NumSpec = { label: 'L', unit: 'mm', min: 0, minExclusive: true, max: 100, empty: 'required' };
const OFF: NumSpec = { label: 'X', unit: 'mm', min: -100, max: 100, signed: true, empty: null };

describe('parseNum', () => {
  it('takes plain decimals only', () => {
    for (const [raw, v] of [
      ['5', 5],
      [' 5 ', 5],
      ['0.5', 0.5],
      ['.5', 0.5],
      ['5.', 5],
      ['100', 100],
    ] as const)
      expect(parseNum(raw, LEN), raw).toEqual({ ok: true, value: v });
    for (const raw of ['0x50', '1e3', '1E3', 'Infinity', 'NaN', '5O', '5 5', '+5', '--5', '5..', '1_0', '١٠', '½', '0b1', '5mm', '.', '-'])
      expect(parseNum(raw, LEN).ok, raw).toBe(false);
  });
  it('refuses a comma with a message, never reads it as a point', () => {
    expect(parseNum('5,5', LEN)).toEqual({ ok: false, why: 'L: use a point for decimals (5.5), not a comma' });
    expect(parseNum('1,000', OFF).ok).toBe(false);
  });
  it('takes a sign only where one means something; -0 is 0', () => {
    expect(parseNum('-5', LEN)).toEqual({ ok: false, why: 'L: no minus sign here (above 0 up to 100 mm)' });
    expect(parseNum('-5', OFF)).toEqual({ ok: true, value: -5 });
    expect(Object.is((parseNum('-0', OFF) as { value: number }).value, 0)).toBe(true);
  });
  it('checks the range, inclusive or exclusive', () => {
    expect(parseNum('0', LEN)).toEqual({ ok: false, why: 'L: 0 is outside above 0 up to 100 mm' });
    expect(parseNum('100.01', LEN).ok).toBe(false);
    expect(parseNum('-100', OFF).ok).toBe(true);
    expect(parseNum('-100.5', OFF).ok).toBe(false);
  });
  it('reads empty as the field says', () => {
    expect(parseNum('', LEN)).toEqual({ ok: false, why: 'L: type a number (above 0 up to 100 mm)' });
    expect(parseNum('  ', OFF)).toEqual({ ok: true, value: null });
    expect(parseNum('', targetSpec('bed', 120))).toEqual({ ok: true, value: 0 });
  });
  it('bounds a target by its limit, or 500 °C when none is served', () => {
    expect(rangeText(targetSpec('bed', 120))).toBe('0 to 120 °C');
    expect(rangeText(targetSpec('bed', null))).toBe('0 to 500 °C');
    expect(parseNum('120.5', targetSpec('bed', 120)).ok).toBe(false);
  });
});
