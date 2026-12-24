// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Test helpers for the resonance section: the recorded exchanges
// (resonance-recorded.json, from scripts/record-resonance.mjs against
// `--sim` daemons), a connected view on a fake socket, the objects it follows.
import { vi } from 'vitest';
import recorded from './resonance-recorded.json';
import { testApp } from '../shell/app-testkit';
import { delta, serve } from '../api/objects-testkit';
import type { ObjectValue, ResonanceApplyResult, ResonanceLastResult, ResonanceResult, Session, Summary } from '../api/types';
import { FakeSocket, doc, fixture, tick } from './testkit';
import { ResonanceView } from './resonance-view.svelte';

export { FakeSocket, delta, fixture, serve, tick };

type Rec = { method: string; params: unknown; response: { result?: unknown; error?: { code: string; message: string } } };
const ex = recorded.exchanges as unknown as Record<string, Rec>;

/** A recorded answer's result. */
export function result<T>(name: string): T {
  const r = ex[name].response.result;
  if (r === undefined) throw new Error(`${name} is a refusal`);
  return structuredClone(r) as T;
}
/** A recorded refusal. */
export function refusal(name: string): { code: string; message: string } {
  const e = ex[name].response.error;
  if (!e) throw new Error(`${name} is not a refusal`);
  return e;
}
export const params = (name: string) => ex[name].params;
export const events = recorded.events;

/** Answer the socket's last `method` request with a recorded exchange. */
export function replay(s: FakeSocket, method: string, name: string): void {
  const r = ex[name].response;
  if (r.error) s.refuse(method, r.error.code, r.error.message);
  else s.answer(method, r.result);
}

type Machine = { state: string; homed: boolean[]; position: number[] };

/** The objects the section follows: idle and ready unless overridden
 *  (`machine: null`: none up). */
export function state(
  over: { summary?: Summary; session?: Session; running?: string | null; machine?: Partial<Machine> | null } = {},
): Record<string, ObjectValue> {
  const m = over.machine === null ? null : { state: 'ready (motors enabled)', homed: [true, true, true], position: [10, 20.5, 0.5], ...over.machine };
  const xyz = <T>(v: T[]) => ({ x: v[0], y: v[1], z: v[2] });
  const o = doc(null, { summary: over.summary });
  return {
    capabilities: o.capabilities,
    daemon: { ...o.daemon, session: over.session ?? 'up', queue_running: over.running ?? null },
    machine: { ...o.machine, state: m?.state ?? null },
    toolhead: { ...o.toolhead, homed: xyz(m?.homed ?? [false, false, false]), live_position: xyz(m?.position ?? [null, null, null]) },
  };
}
export const measuring = () => state({ running: 'resonance.measure' });

/** The daemon's sentence (`ESTIMATE` in crates/kiseki-machine/src/resonance/mod.rs). */
export const ESTIMATE = 'Resonance frequency is clear, but shape is not ideal: remaining vibration is an estimate.';

/** The daemon's `config_text` and `output` for a result's figures: the
 *  format strings of `AxisResult::config_text`
 *  (crates/kiseki-machine/src/resonance/mod.rs) and `resonance_result`
 *  (crates/kiseki-printer/src/convert.rs). A test holds them to the
 *  recorded result. */
export function daemonText(r: ResonanceResult): Pick<ResonanceResult, 'config_text' | 'output'> {
  const s = r.candidates[r.suggested];
  const percent = (x: number) => (x * 100 < 0.5 ? 'under 1 %' : `${(x * 100).toFixed(0)} %`);
  const pct = (x: number) => (x < 0.01 ? '<1 %' : `${(x * 100).toFixed(0)} %`);
  const under = (x: number) => `${Math.max(Math.ceil(x * 100 - 1e-9), 1)} %`;
  const left = (x: number, worst: boolean) => (r.unresolved ? 'not known' : !r.warning ? pct(x) : worst ? `<${under(x)}` : '-');
  const what = r.unresolved
    ? '; the resonance frequency is not clear, so this shaper may be wrong: check with a test print'
    : r.warning
      ? `; ${ESTIMATE.slice(0, -1)}, probably under ${under(s.worst)}: check with a test print`
      : `, remaining vibration ${percent(s.remaining)}, at most ${percent(s.worst)} if the resonances are up to ${(r.tolerance * 100).toFixed(0)} % off${r.flagged ? '; above the 10 % target' : ''}`;
  const A = r.axis.toUpperCase();
  const col = (v: string, n: number) => v.padStart(n);
  const output = [
    ...r.modes.map(
      (m) =>
        `${A}: resonance ${m.frequency.toFixed(1)} Hz, damping ${m.damping_unresolved ? 'at most 0.02' : m.damping.toFixed(3)}, peak gain ${m.peak_gain.toFixed(1)}${m.poorly_resolved ? ' (frequency not clear)' : ''}`,
    ),
    ['type', col('Hz', 8), col('damping', 8), col('remaining', 10), col(`worst ±${(r.tolerance * 100).toFixed(0)}%`, 10), col('length', 9), col('corner', 9)].join(' '),
    ...r.candidates.map(
      (c, i) =>
        `${c.shaper.padEnd(4)} ${col(c.frequency.toFixed(1), 8)} ${col(c.damping.toFixed(2), 8)} ${col(left(c.remaining, false), 10)} ${col(left(c.worst, true), 10)} ${col(c.length_ms.toFixed(1), 6)} ms ${col(c.corner_cut_mm.toFixed(3), 6)} mm${i === r.suggested ? '  <- suggested' : ''}`,
    ),
  ];
  if (r.unresolved && r.advice) output.push(r.advice);
  if (r.warning) output.push(`${r.warning} Check with a test print.`);
  if (r.flagged && !r.unresolved) output.push('no shaper reaches the 10 % target: the one with the least worst case is suggested');
  output.push(
    `${r.samples} samples, ${r.lost} lost, ${r.overflows} FIFO overflows, alignment within ${r.alignment_ms.toFixed(1)} ms, scale ${r.scale.toFixed(2)}`,
    r.unresolved ? 'not in force; as config text:' : `not in force yet: \`resonance apply ${r.axis}\` uses the suggested shaper and saves it. As config text:`,
  );
  return { config_text: `axis "${r.axis}" { ${s.config_line} }   // measured${what}`, output };
}

/** The recorded X result as the daemon would send it for plants the sim
 *  does not have: no candidate reaches the target (the least worst case is
 *  suggested), or the frequency is not clear. */
export function flagged(): ResonanceResult {
  const r = result<ResonanceResult>('measure-x');
  r.flagged = true;
  r.candidates = r.candidates.map((c) => ({ ...c, remaining: c.remaining + 0.12, worst: c.worst + 0.2, passes: false }));
  r.suggested = r.candidates.reduce((best, c, i) => (c.worst < r.candidates[best].worst ? i : best), 0);
  return { ...r, ...daemonText(r) };
}
export function unresolved(): ResonanceResult {
  const r = result<ResonanceResult>('measure-x');
  r.unresolved = true;
  r.flagged = true;
  r.advice = 'the resonance frequency is not clear: the strongest peak is near 48.0 Hz, but the response around it does not fit a resonance there, so the real frequency may be another. Measure again with the glide';
  r.modes = r.modes.map((m) => ({ ...m, poorly_resolved: true }));
  return { ...r, ...daemonText(r) };
}
/** A clear frequency with a shape that is not ideal: applied, with the
 *  daemon's warning. */
export function estimated(): ResonanceResult {
  const r = result<ResonanceResult>('measure-x');
  r.warning = ESTIMATE;
  r.tolerance = 0.1;
  r.suggested = 1;
  return { ...r, ...daemonText(r) };
}
export function lastWith(x: Partial<ResonanceLastResult['x']>): ResonanceLastResult {
  const l = result<ResonanceLastResult>('last-empty');
  return { ...l, x: { ...l.x, ...x } };
}
/** `resonance.apply`'s answer for a candidate above the target, in the
 *  daemon's words (crates/kiseki-printer/src/core.rs `resonance_apply`). */
export function appliedAbove(r: ResonanceResult): ResonanceApplyResult {
  const c = r.candidates[r.suggested];
  return {
    axis: 'x',
    shaper: c,
    saved: '/tmp/kiseki-sim-corexy.saved-data.kdl',
    output: [
      `X: ${c.config_line} in force now and saved to /tmp/kiseki-sim-corexy.saved-data.kdl`,
      `X: above the 10 % target: this shaper leaves ${(c.remaining * 100).toFixed(0)} % of the vibration predicted (${(c.worst * 100).toFixed(0)} % at worst within ±5 % of the frequency); no candidate reaches the target, this is the best`,
    ],
  };
}

/** A view connected to a fake socket, its first reads answered. */
export async function rig(d = state(), last: ResonanceLastResult = result('last-empty'), authLost: () => void = () => {}) {
  const sockets: FakeSocket[] = [];
  const app = testApp(() => {
    const s = new FakeSocket();
    sockets.push(s);
    return s;
  }, authLost);
  const view = new ResonanceView(app);
  app.start();
  view.start();
  const s = sockets[0];
  s.onopen?.();
  s.push(fixture.hello);
  await serve(s, d);
  s.answer('resonance.last', last);
  await tick();
  return { view, app, s, sockets };
}

/** A passing check of X with the recorded narrow band. */
export async function checked(r: Awaited<ReturnType<typeof rig>>, name = 'check-narrow') {
  r.view.input.from = '20';
  r.view.input.to = '70';
  const c = r.view.check('x');
  replay(r.s, 'resonance.check', name);
  await c;
}

/** The machine not ready, as after a reload. */
export const configured = () => state({ machine: { state: 'configured (motors released)', homed: [false, false, false] } });

/** Drop the connection and open the next one, up to its hello. */
export async function reconnect(r: Awaited<ReturnType<typeof rig>>) {
  vi.useFakeTimers({ toFake: ['setTimeout'] });
  r.sockets.at(-1)!.close();
  await vi.advanceTimersByTimeAsync(600);
  vi.useRealTimers();
  const s = r.sockets.at(-1)!;
  s.onopen?.();
  s.push(fixture.hello);
  await tick();
  return s;
}
