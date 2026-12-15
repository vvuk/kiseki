// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The control panels' typed requests over the app's one sender
// (`App.run`): one request per click, never re-sent, busy per method, the
// daemon's refusal in the banner. Which are enabled is `controls.ts`.
import type { App } from '../shell/app.svelte';
import type { FactorsState, GcodeOffsetState, OutputResult } from '../api/types';

export class Actions {
  constructor(readonly app: App) {}

  /** Live G-code offset: add `mm` to one axis. One request per call,
   * never re-sent (a lost answer is not retried: the `gcode_offset`
   * object shows the value in force). */
  adjustOffset(axis: 'x' | 'y' | 'z', mm: number): Promise<GcodeOffsetState | null> {
    return this.app.run('gcode_offset.adjust', { [axis]: mm });
  }

  /** Live G-code offset: set X and Y (mm; a blank field stays). */
  setOffsetXY(x: number | null, y: number | null): Promise<GcodeOffsetState | null> {
    const p: { x?: number; y?: number } = {};
    if (x != null && Number.isFinite(x)) p.x = x;
    if (y != null && Number.isFinite(y)) p.y = y;
    if (p.x === undefined && p.y === undefined) return Promise.resolve(null);
    return this.app.run('gcode_offset.set', p);
  }

  /** Jog one axis by `mm` (machine coordinates; `e`: filament mm). One
   *  request per click, never re-sent; one jog at a time (a click while
   *  one runs sends nothing: fast clicks would queue jogs that keep
   *  running after the user stops). `speed`: mm/s (absent: the
   *  daemon's default). */
  jog(axis: 'x' | 'y' | 'z' | 'e', mm: number, speed?: number | null): Promise<OutputResult | null> {
    if (this.app.isBusy('machine.jog')) return Promise.resolve(null);
    const p: { x?: number; y?: number; z?: number; e?: number; speed?: number } = { [axis]: mm };
    if (speed != null && Number.isFinite(speed) && speed > 0) p.speed = speed;
    return this.app.run('machine.jog', p);
  }

  /** Home the given axes (empty: all). */
  home(axes: ('x' | 'y' | 'z')[]): Promise<OutputResult | null> {
    return this.app.run('machine.home', { axes });
  }

  /** One heater's target, °C (0: off). */
  setTarget(heater: string, target: number): Promise<OutputResult | null> {
    if (!Number.isFinite(target)) {
      this.app.refuse('heater.set_target', `${heater}: not a number`);
      return Promise.resolve(null);
    }
    return this.app.run('heater.set_target', { heater, target });
  }

  /** Every heater off. */
  allHeatersOff(): Promise<OutputResult | null> {
    return this.app.run('heater.off_all', {});
  }

  /** One fan's duty, 0..1. */
  setFan(fan: string, duty: number): Promise<OutputResult | null> {
    return this.app.run('fan.set', { fan, duty });
  }

  /** Speed and/or flow factor, percent (1..1000). One request per call,
   *  never re-sent; the `factors` object shows the value in force. */
  setFactors(f: { speed?: number; flow?: number }): Promise<FactorsState | null> {
    const p: { speed?: number; flow?: number } = {};
    if (f.speed !== undefined && Number.isFinite(f.speed)) p.speed = f.speed;
    if (f.flow !== undefined && Number.isFinite(f.flow)) p.flow = f.flow;
    if (p.speed === undefined && p.flow === undefined) return Promise.resolve(null);
    return this.app.run('factors.set', p);
  }
}
