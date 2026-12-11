// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Reading a fan snapshot from this and older streams (docs/monitor.md
// "snap"): an older stream has no `set_duty`, its `duty` is the set duty
// and a forced fan ran at full.
import type { FanSnap } from './types';

/** The duty the fan runs at, 0..1 of its max-power. */
export function fanRunning(s: FanSnap | undefined): number {
  if (!s) return 0;
  return s.set_duty == null && s.forced ? 1 : s.duty;
}

/** The duty set, 0..1 of its max-power. */
export function fanSet(s: FanSnap | undefined): number {
  if (!s) return 0;
  return s.set_duty ?? s.duty;
}
