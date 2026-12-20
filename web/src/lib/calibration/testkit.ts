// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Test helpers for the calibration view tests: a fake socket, the
// objects the eddy page follows, and a connected view.
import fixture from '../api/fixture.json';
import type { SocketLike } from '../api/client';
import { testApp } from '../shell/app-testkit';
import { ALL, delta, serve } from '../api/objects-testkit';
import type { AxesBool, EddyCalibrationObj, MachineObj, ObjectValue, Summary, ToolheadObj } from '../api/types';
import { EddyCalView } from './eddy.svelte';

export { fixture };

export class FakeSocket implements SocketLike {
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  sent: { id: number; method: string; params: unknown }[] = [];
  send(data: string): void {
    this.sent.push(JSON.parse(data));
  }
  close(): void {
    this.onclose?.();
  }
  push(v: unknown): void {
    this.onmessage?.({ data: JSON.stringify(v) });
  }
  of(method: string) {
    return this.sent.filter((r) => r.method === method);
  }
  last(method: string) {
    return this.of(method).at(-1)!;
  }
  answer(method: string, result: unknown): void {
    this.push({ id: this.last(method).id, result });
  }
  refuse(method: string, code: string, message = 'no'): void {
    this.push({ id: this.last(method).id, error: { code, message, summary: null } });
  }
}

/** Every procedure available (the fixture's capabilities say none is). */
export const CAPS_ALL = Object.fromEntries(
  ['probe', 'bed_mesh', 'z_tilt', 'eddy_calibration', 'resonance_x', 'resonance_y'].map((k) => [k, { available: true, reason: null }]),
);

export const eddyBase = ALL['calibration.eddy'] as unknown as EddyCalibrationObj;
const toolhead = ALL.toolhead as unknown as ToolheadObj;

/** The objects the eddy page follows, `calibration.eddy` changed (null:
 *  no probe in force); the daemon idle unless `over` says otherwise. */
export function doc(
  eddy: Partial<EddyCalibrationObj> | null,
  over: { summary?: Summary; machine?: Partial<MachineObj>; homed?: Partial<AxesBool> } = {},
): Record<string, ObjectValue> {
  return {
    daemon: { ...ALL.daemon, summary: over.summary ?? 'idle' },
    machine: { ...ALL.machine, ...over.machine },
    toolhead: { ...ALL.toolhead, homed: { ...toolhead.homed, ...over.homed } },
    config: ALL.config,
    capabilities: CAPS_ALL as unknown as ObjectValue,
    'calibration.eddy': (eddy === null ? { ...eddyBase, probe: null } : { ...eddyBase, ...eddy }) as unknown as ObjectValue,
  };
}
export const session = (step = 'open') => ({ id: 77, started_by: 2, step });
export const tick = () => new Promise((r) => setTimeout(r, 0));

export function rig(now?: () => number) {
  const sockets: FakeSocket[] = [];
  const app = testApp(() => {
    const s = new FakeSocket();
    sockets.push(s);
    return s;
  });
  const view = new EddyCalView(app, now);
  app.start();
  view.start();
  const s = sockets[0];
  s.onopen?.();
  s.push(fixture.hello);
  return { view, app, s, sockets };
}

const served = new WeakSet<FakeSocket>();

/** The daemon's objects become `d`: the first time on a socket the
 *  answer to the page's subscription, then a delta. */
export async function reread(s: FakeSocket, d: Record<string, ObjectValue>) {
  if (!served.has(s)) {
    served.add(s);
    await serve(s, d);
    return;
  }
  await tick();
  s.push(delta(d));
  await tick();
}
