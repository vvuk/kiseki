// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import { fanRunning, fanSet } from './fan';

describe('fan snapshot reading', () => {
  it('reads an older stream: duty is the set duty, forced ran at full', () => {
    expect(fanRunning({ duty: 0.25, forced: true })).toBe(1);
    expect(fanSet({ duty: 0.25, forced: true })).toBe(0.25);
    expect(fanRunning({ duty: 0.25, forced: false })).toBe(0.25);
  });
  it('reads this stream: duty is what it runs at', () => {
    const s = { duty: 0.6, set_duty: 0.25, forced: true };
    expect(fanRunning(s)).toBe(0.6);
    expect(fanSet(s)).toBe(0.25);
  });
  it('reads a missing snapshot as off', () => {
    expect(fanRunning(undefined)).toBe(0);
    expect(fanSet(undefined)).toBe(0);
  });
});
