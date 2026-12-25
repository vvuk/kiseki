// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The resonance measurement on the calibration page
//: a front end to the
// daemon's `resonance.check`, `.measure`, `.last` and `.apply`.
//
// The daemon owns the measurement and decides everything: this page sends
// one request per click, never re-sends one, shows the daemon's numbers and
// messages as they come, and reads the state again on every new connection.
// The state is the daemon's objects (`daemon`, `machine`, `toolhead`).
// A passed check is a snapshot: it is dropped on any sign that the machine
// changed (a shaper apply drops the check of its own axis only), and
// Measure sends the check's range and acceleration, so the daemon runs what
// the page announced or refuses.
// A running measurement is the queue's running command
// (`daemon.queue_running == "resonance.measure"`), whoever started it; its progress
// is the `resonance` progress events.
import { ApiFailure, apiProblem, type ApiClient, type Link } from '../api/client';
import { NO_OBJECTS, type ObjectStore, type Objects, type Want } from '../api/objects';
import { capabilityWhy } from '../control/capabilities';
import type {
  CapabilitiesObj,
  ConfigObj,
  DaemonObj,
  Hello,
  MachineObj,
  Notification,
  ResonanceApplyResult,
  ResonanceAxisLast,
  ResonanceCheckResult,
  ResonanceLastResult,
  ResonanceParams,
  ResonanceResponse,
  ResonanceResult,
  Session,
  ShaperObj,
  Summary,
  ToolheadObj,
} from '../api/types';
import type { App } from '../shell/app.svelte';

export type Axis = 'x' | 'y';
export const AXES: readonly Axis[] = ['x', 'y'];

/** The objects the section follows. */
export const RESONANCE_WANT: Want = { daemon: null, machine: null, toolhead: null, capabilities: ['resonance_x', 'resonance_y'], shaper: null, config: ['axes'] };

/** What the section reads of those objects. */
export interface Seen {
  summary: Summary;
  session: Session;
  /** The command the daemon runs now. */
  running: string | null;
  /** Null while no machine is up. */
  machine: { state: string; homed: boolean[]; position: (number | null)[] } | null;
  /** The daemon's reason an axis cannot be measured (`capabilities`), per axis; null: it can, or the daemon does not say. */
  unavailable: Record<Axis, string | null>;
  /** The shaper in force per axis; null: none, or not known. */
  shaper: Record<Axis, { type: string; frequency: number | null } | null>;
  /** The middle of the X and Y travel, mm; null: not known. */
  middle: Record<Axis, number> | null;
}

function seen(o: Objects): Seen | null {
  const d = o.get<DaemonObj>('daemon');
  const m = o.get<MachineObj>('machine');
  const t = o.get<ToolheadObj>('toolhead');
  const caps = o.get<CapabilitiesObj>('capabilities');
  const sh = o.get<ShaperObj>('shaper');
  const ax = o.get<ConfigObj>('config')?.axes;
  if (!d || !m || !t) return null;
  const inForce = (a: Axis) => {
    const s = sh?.[a];
    return s?.type != null && s.type !== 'none' ? { type: s.type, frequency: s.frequency } : null;
  };
  const mid = (a: Axis) => (ax?.[a]?.min != null && ax[a].max != null ? (ax[a].min + ax[a].max) / 2 : null);
  const [mx, my] = [mid('x'), mid('y')];
  const xyz = <T>(v: { x: T; y: T; z: T }): T[] => [v.x, v.y, v.z];
  return {
    summary: d.summary,
    session: d.session,
    running: d.queue_running,
    unavailable: { x: capabilityWhy(caps, 'resonance_x'), y: capabilityWhy(caps, 'resonance_y') },
    shaper: { x: inForce('x'), y: inForce('y') },
    middle: mx !== null && my !== null ? { x: mx, y: my } : null,
    machine: m.state === null ? null : { state: m.state, homed: xyz(t.homed), position: xyz(t.live_position) },
  };
}

/** The method name a running measurement shows as in `daemon.queue_running`. */
export const MEASURE = 'resonance.measure';

/** Said when the connection drops with a request in flight. */
export const LOST_NOTE =
  'The connection to the daemon was lost while a request was in flight; it was not sent again. A measurement belongs to the daemon and goes on without this page: when the connection is back the page reads the state again.';
/** How long a passed check stands when nothing else drops it. */
export const CHECK_TTL_MS = 60_000;
/** How far one press of Raise Z goes up, mm. */
export const RAISE_BY = 10;
/** Queued commands that leave a passed check true (they move nothing). */
const HARMLESS = ['resonance.check', 'eddy.status'];
/** Said when the daemon answers `busy`. */
export const BUSY_NOTE = 'The daemon is busy, so nothing was started. Wait for it to finish and press again.';

/** The lowest and highest frequency the daemon sweeps, Hz
 *  (`RESONANCE_F_MIN` and `RESONANCE_F_MAX` of kiseki-config). */
export const SWEEP_HZ = [5, 150] as const;

/** How hard a sweep can shake, mm/s² per Hz (`RESONANCE_ACCEL_PER_HZ_RANGE`
 *  of kiseki-config). */
export const PER_HZ = [10, 500] as const;

/** How far an axis can glide under the shaking, mm (0 besides: no glide), and
 *  with what acceleration, mm/s² (`RESONANCE_GLIDE_DISTANCE_RANGE` and
 *  `RESONANCE_GLIDE_ACCEL_RANGE` of kiseki-config). */
export const GLIDE_MM = [5, 200] as const;
export const GLIDE_ACCEL = [100, 5000] as const;

/** The sweep's parameters as typed (empty: the config's value). */
export interface SweepInput {
  from: string;
  to: string;
  maxAccel: string;
  perHz: string;
  glide: string;
  glideAccel: string;
}

/** A field's number, `undefined` for an empty field, or why it is not one.
 *  Digits with an optional decimal point only: nothing is reinterpreted. */
function fieldNumber(v: string, what: string): number | string | undefined {
  const t = v.trim();
  if (t === '') return undefined;
  if (t.includes(',')) return `${what}: "${t}" has a comma; write decimals with a dot and no thousands separators`;
  const n = /^(\d+(\.\d*)?|\.\d+)$/.test(t) ? Number(t) : NaN;
  return Number.isFinite(n) && n > 0 ? n : `${what}: "${t}" is not a positive number (digits and a dot); leave it empty for the config's value`;
}

/** The parameters for a request, or the reason they cannot be sent. Only
 *  the form is checked here (numbers, order, the sweep's bounds, a known cap);
 *  the daemon checks everything else and its refusal is shown as it comes. */
export function sweepParams(axis: Axis, s: SweepInput, cap: number | null, band: [number, number] | null = null): ResonanceParams | string {
  const p: ResonanceParams = { axis };
  const f = fieldNumber(s.from, 'From');
  const t = fieldNumber(s.to, 'To');
  const a = fieldNumber(s.maxAccel, 'Acceleration');
  const k = fieldNumber(s.perHz, 'Strength');
  // 0 is a glide distance too: none.
  const g = /^\s*0+(\.0*)?\s*$/.test(s.glide) ? 0 : fieldNumber(s.glide, 'Glide distance');
  const ga = fieldNumber(s.glideAccel, 'Glide acceleration');
  for (const v of [f, t, a, k, g, ga]) if (typeof v === 'string') return v;
  if (typeof f === 'number') p.f_min = f;
  if (typeof t === 'number') p.f_max = t;
  if (typeof a === 'number') p.max_accel = a;
  if (typeof k === 'number') p.accel_per_hz = k;
  if (typeof g === 'number') p.glide_distance = g;
  if (typeof ga === 'number') p.glide_accel = ga;
  for (const [what, v] of [['From', p.f_min], ['To', p.f_max]] as const) {
    if (v !== undefined && (v < SWEEP_HZ[0] || v > SWEEP_HZ[1])) return `${what}: a sweep can go from ${SWEEP_HZ[0]} to ${SWEEP_HZ[1]} Hz`;
  }
  if (p.accel_per_hz !== undefined && (p.accel_per_hz < PER_HZ[0] || p.accel_per_hz > PER_HZ[1])) return `Strength: from ${PER_HZ[0]} to ${PER_HZ[1]} mm/s² per Hz`;
  if (p.glide_distance !== undefined && p.glide_distance !== 0 && (p.glide_distance < GLIDE_MM[0] || p.glide_distance > GLIDE_MM[1])) return `Glide distance: 0 (no glide) or from ${GLIDE_MM[0]} to ${GLIDE_MM[1]} mm`;
  if (p.glide_accel !== undefined && (p.glide_accel < GLIDE_ACCEL[0] || p.glide_accel > GLIDE_ACCEL[1])) return `Glide acceleration: from ${GLIDE_ACCEL[0]} to ${GLIDE_ACCEL[1]} mm/s²`;
  // An empty field is the config's end of the range (once a check told it).
  const [lo, hi] = [p.f_min ?? band?.[0], p.f_max ?? band?.[1]];
  if (lo !== undefined && hi !== undefined && lo >= hi) return `From must be below To (${lo} to ${hi} Hz)`;
  if (p.max_accel !== undefined && cap !== null && p.max_accel > cap) {
    return `Acceleration: at most the config's resonance-test max-accel, ${cap} mm/s²; it can only be lowered here`;
  }
  return p;
}

/** Same request: a check stands for a measurement with these parameters. */
export function sameParams(a: ResonanceParams, b: ResonanceParams): boolean {
  return a.axis === b.axis && a.f_min === b.f_min && a.f_max === b.f_max && a.max_accel === b.max_accel && a.accel_per_hz === b.accel_per_hz && a.glide_distance === b.glide_distance && a.glide_accel === b.glide_accel && a.accel === b.accel;
}

/** One check's outcome, per axis. */
export interface CheckOutcome {
  params: ResonanceParams;
  result: ResonanceCheckResult | null;
  /** The daemon's refusal, in full. */
  error: string | null;
}

/** The figures of a run that the page announces before it. */
export type Figures = Pick<ResonanceCheckResult, 'band' | 'duration_s' | 'max_accel' | 'travel' | 'start'>;

/** The figures of the daemon's pre-flight progress line
 *  (`kiseki_api::text::resonance_check_lines`), or null for another line. */
export function lineFigures(m: string): Figures | null {
  const r = /^[XY]: sweep (\d+) to (\d+) Hz in ([\d.]+) s at up to (\d+) mm\/s².*; travel ([+-][\d.]+) to ([+-][\d.]+) mm from (-?[\d.]+) /.exec(m);
  if (!r) return null;
  const n = r.slice(1).map(Number);
  return { band: [n[0], n[1]], duration_s: n[2], max_accel: n[3], travel: [n[4], n[5]], start: n[6] };
}

/** Where the daemon's figures differ from the announced ones, in words.
 *  Tolerances are half the last digit the daemon prints. */
export function differences(announced: Figures, ran: Figures): string[] {
  const out: string[] = [];
  const far = (a: number, b: number, tol: number) => !(Math.abs(a - b) <= tol + 1e-9);
  const one = (what: string, text: (f: Figures) => string, differ: boolean) => {
    if (differ) out.push(`${what}: announced ${text(announced)}, the daemon: ${text(ran)}`);
  };
  one('acceleration', (f) => `up to ${f.max_accel} mm/s²`, far(announced.max_accel, ran.max_accel, 0.5));
  one('range', (f) => `${f.band[0]} to ${f.band[1]} Hz`, far(announced.band[0], ran.band[0], 0.5) || far(announced.band[1], ran.band[1], 0.5));
  one('duration', (f) => `${f.duration_s.toFixed(1)} s`, far(announced.duration_s, ran.duration_s, 0.05));
  one(
    'travel',
    (f) => `${f.travel[0].toFixed(2)} to ${f.travel[1].toFixed(2)} mm from ${f.start.toFixed(2)}`,
    far(announced.travel[0], ran.travel[0], 0.005) || far(announced.travel[1], ran.travel[1], 0.005) || far(announced.start, ran.start, 0.005),
  );
  return out;
}

/** What the page shows for an axis's latest run (from `resonance.last`). */
export type LastView =
  | { kind: 'unknown' }
  | { kind: 'none' }
  | { kind: 'cleared' }
  /** The latest run gave no result: its message, and the result of an
   *  earlier run if the daemon still holds one (nothing suggested from it). */
  | { kind: 'failed'; error: string; older: ResonanceResult | null; response: ResonanceResponse | null }
  | { kind: 'result'; result: ResonanceResult };

export function lastView(a: ResonanceAxisLast | null | undefined): LastView {
  if (!a) return { kind: 'unknown' };
  if (a.error !== null) return { kind: 'failed', error: a.error, older: a.result, response: a.response ?? null };
  if (a.result) return { kind: 'result', result: a.result };
  return a.cleared ? { kind: 'cleared' } : { kind: 'none' };
}

/** The summaries in which a measurement or apply is refused for a job. */
export function jobBlocks(d: Seen | null): boolean {
  return d?.summary === 'printing' || d?.summary === 'paused';
}

/** "remaining" and "worst" as the daemon's text output writes them. */
export function pctText(v: number): string {
  if (!Number.isFinite(v)) return '–';
  return v < 0.01 ? '<1 %' : `${(v * 100).toFixed(0)} %`;
}

/** The bound of an estimated fraction, to say "probably under" with (the
 *  daemon's `under`): whole percent, rounded up, at least 1 %. */
export function under(v: number): string {
  return `${Math.max(Math.ceil(v * 100 - 1e-9), 1)} %`;
}

/** "remaining" (`ideal`) or "worst" as far as the result knows it: of an
 *  estimate only the worst case is given, as a bound. */
export function leftText(r: ResonanceResult, v: number, ideal = false): string {
  if (r.unresolved) return 'not known';
  if (!r.warning || !Number.isFinite(v)) return pctText(v);
  return ideal ? '–' : `<${under(v)}`;
}

/** The one figure shown for a shaper. */
export function oneLeft(r: ResonanceResult, c: { remaining: number; worst: number }): string {
  return r.warning && !r.unresolved && Number.isFinite(c.worst) ? `probably under ${under(c.worst)}` : leftText(r, c.remaining, true);
}

function moved(a: NonNullable<Seen['machine']>, b: NonNullable<Seen['machine']>): boolean {
  return a.homed.join() !== b.homed.join() || a.position.join() !== b.position.join();
}

/** A refusal or failure in full, with its method. */
function describe(e: unknown): string {
  if (e instanceof ApiFailure) return e.message;
  return e instanceof Error ? e.message : String(e);
}

/** Every sample of the axis's latest sweep as CSV: the notes as `#` lines,
 *  the columns, one line per sample. */
export async function sweepCsv(client: Pick<ApiClient, 'call'>, axis: Axis): Promise<string> {
  const lines: string[] = [];
  let from = 0;
  let t: number | null = null;
  for (;;) {
    const d = await client.call('resonance.data', { axis, from, count: 4096 });
    if (t !== null && d.t_s !== t) throw new Error('another sweep replaced the samples meanwhile: save again');
    if (t === null) lines.push(...d.notes.map((n) => `# ${n}`), d.columns.join(','));
    t = d.t_s;
    for (const r of d.rows) lines.push(r.join(','));
    from += d.rows.length;
    if (d.rows.length === 0 || from >= d.total) return `${lines.join('\n')}\n`;
  }
}

function download(name: string, text: string): void {
  const url = URL.createObjectURL(new Blob([text], { type: 'text/csv' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.click();
  // Not at once: some browsers have not begun to read it yet.
  setTimeout(() => URL.revokeObjectURL(url), 10_000);
}

export class ResonanceView {
  client: ApiClient;
  link = $state<Link>('connecting');
  attempt = $state(0);
  hello = $state.raw<Hello | null>(null);
  problem = $state<string | null>(null);
  state = $state.raw<Seen | null>(null);
  store: ObjectStore;
  last = $state.raw<ResonanceLastResult | null>(null);
  input = $state<SweepInput>({ from: '', to: '', maxAccel: '', perHz: '', glide: '', glideAccel: '' });
  /** The config's acceleration cap, from a check sent without a lower value. */
  cap = $state<number | null>(null);
  /** The config's band, from a check sent without a range. */
  band = $state.raw<[number, number] | null>(null);
  checks = $state.raw<Record<Axis, CheckOutcome | null>>({ x: null, y: null });
  /** Why a passed check of an axis was dropped, until the next check. */
  dropped = $state.raw<Record<Axis, string | null>>({ x: null, y: null });
  /** Where a measurement of this page differs from what was announced. */
  differs = $state.raw<Record<Axis, string[] | null>>({ x: null, y: null });
  /** The objects of this connection's subscription are here and live. */
  current = $state(false);
  /** The store's error (a refused list or subscribe). */
  refused = $state<string | null>(null);
  /** A refusal of this page's `resonance.measure` (pre-flight refusals are
   *  not kept by the daemon), per axis, until the next measure. */
  measureError = $state.raw<Record<Axis, string | null>>({ x: null, y: null });
  /** The answer to this page's last apply, per axis. */
  applied = $state.raw<Record<Axis, { ok: ResonanceApplyResult | null; error: string | null } | null>>({ x: null, y: null });
  /** Samples are being fetched to save them. */
  saving = $state(false);
  /** Why they could not be saved, per axis. */
  saveError = $state.raw<Record<Axis, string | null>>({ x: null, y: null });
  /** A request is in flight: every start button waits. */
  pending = $state<string | null>(null);
  /** This page's measurement in flight (axis). */
  measuring = $state<Axis | null>(null);
  /** The progress lines of the measurement running now (verbatim). */
  progress = $state.raw<string[]>([]);
  /** `progress` is of a run that has ended: the axis in it is not the one
   *  a new run measures. */
  private over = $state(false);
  note = $state<string | null>(null);
  failure = $state<string | null>(null);
  /** Bumped by every drop of an axis: a check answered across one does not
   *  stand. */
  private epoch: Record<Axis, number> = { x: 0, y: 0 };
  private expiry: Partial<Record<Axis, { timer: ReturnType<typeof setTimeout>; at: number }>> = {};
  private announced: { axis: Axis; check: ResonanceCheckResult } | null = null;
  private reading: Promise<void> | null = null;
  private again = false;
  /** The last look of the store applied. */
  private looked: Objects = NO_OBJECTS;
  /** The results are still to be read on this connection. */
  private unread = false;

  private detach: (() => void) | null = null;

  /** On the app's one connection (`App`): the wants join its
   *  subscription while the page is open; the `event` and `console`
   *  topics are the app's (G-code run by any client moves the toolhead). */
  constructor(readonly app: App) {
    this.client = app.client;
    this.store = app.store;
  }

  start(): void {
    if (this.detach) return;
    this.detach = this.app.attach(
      {
        hello: (h) => this.onHello(h),
        note: (n) => this.onNote(n),
        change: () => {
          this.link = this.app.link;
          this.attempt = this.app.attempt;
          if (this.link !== 'open') this.current = false;
        },
        objects: () => this.onObjects(),
      },
      RESONANCE_WANT,
    );
    // The log came before this view: the run's lines so far.
    for (const e of this.app.events) if (e.progress === 'resonance') this.addProgress(e.message);
  }

  stop(): void {
    for (const a of AXES) clearTimeout(this.expiry[a]?.timer);
    this.detach?.();
    this.detach = null;
  }

  get linked(): boolean {
    return this.link === 'open' && !this.problem;
  }

  /** The values shown are current: the connection is open and the
   *  store's subscription is live and not refused. */
  get live(): boolean {
    // `current` first: the store's own fields are not reactive.
    return this.current && this.link === 'open' && this.store.live && this.store.error === null;
  }

  /** Why the values are not current (`null` when they are): reconnecting,
   *  updating after a re-subscribe, or the subscription refused. */
  get staleWhy(): string | null {
    if (this.live) return null;
    if (this.link !== 'open') return 'reconnecting to the daemon';
    if (this.refused) return this.refused;
    return 'waiting for the current values';
  }

  /** A measurement runs on the daemon (from any client). */
  get running(): boolean {
    return this.state?.running === MEASURE;
  }

  /** The axis measured now, by any client; null: none, or not known. */
  get runAxis(): Axis | null {
    if (this.measuring) return this.measuring;
    if (this.over) return null;
    const a = this.running ? /^([XY]):/.exec(this.progress[0] ?? '')?.[1] : undefined;
    return a === 'X' ? 'x' : a === 'Y' ? 'y' : null;
  }

  /** Why nothing can be started now, or null. */
  get blocked(): string | null {
    if (!this.linked) return 'Not connected to the daemon.';
    const d = this.state;
    if (!d || !this.current) {
      // The store gives up after a few retries: say why nothing arrives.
      if (this.refused) return `The daemon refused the page's object subscription: ${this.refused}. If this stays, reload the page.`;
      return "Waiting for the daemon's state.";
    }
    if (jobBlocks(d)) return `A print is ${d.summary === 'paused' ? 'paused' : 'running'}: the daemon refuses a measurement and apply until it has ended.`;
    if (this.running) return 'A measurement is running.';
    if (!d.machine) return `No machine: the daemon is ${d.summary}.`;
    return null;
  }

  /** Why a check or measurement cannot start now (`blocked`, or a machine
   *  that is not ready: the daemon refuses both then), or null. Apply is
   *  held back by `blocked` only. */
  get blockedMeasure(): string | null {
    const b = this.blocked;
    if (b !== null) return b;
    const m = this.state?.machine;
    if (m && !m.state.startsWith('ready')) {
      return `The machine is ${m.state}: a check or measurement needs it ready (motors enabled) with the measured axis homed.`;
    }
    return null;
  }

  /** Why `axis` cannot be checked or measured on this config (the daemon's
   *  `capabilities` reason), or null. */
  unavailableWhy(axis: Axis): string | null {
    return this.state?.unavailable[axis] ?? null;
  }

  /** The parameters for `axis` from the form, or why they cannot be sent. */
  params(axis: Axis): ResonanceParams | string {
    return sweepParams(axis, this.input, this.cap, this.band);
  }

  /** Measure is offered after a passing check of the same parameters
   *  (its figures are what the page states before the run). */
  passedCheck(axis: Axis): ResonanceCheckResult | null {
    const c = this.checks[axis];
    const p = this.params(axis);
    if (!c?.result || typeof p === 'string' || !sameParams(c.params, p)) return null;
    return c.result;
  }

  /** Drop every passed check: something it was a snapshot of changed. */
  private drop(why: string): void {
    for (const a of AXES) this.dropAxis(a, why);
  }

  /** The same for one axis, a check of it in flight included. */
  private dropAxis(a: Axis, why: string): void {
    this.epoch[a] += 1;
    this.dropOne(a, why);
  }

  /** A shaper apply changes its own axis only. */
  private applying(a: Axis): void {
    this.dropAxis(a, `a shaper was applied to ${a.toUpperCase()}`);
  }

  private dropOne(a: Axis, why: string): void {
    if (!this.checks[a]?.result) return;
    clearTimeout(this.expiry[a]?.timer);
    this.checks = { ...this.checks, [a]: null };
    this.dropped = { ...this.dropped, [a]: why };
  }

  /** The machine (or config) is another one: what was learnt or answered
   *  about it no longer holds. */
  private forget(): void {
    this.cap = null;
    this.band = null;
    this.measureError = { x: null, y: null };
    this.applied = { x: null, y: null };
    this.differs = { x: null, y: null };
  }

  onHello(h: Hello): void {
    // A new connection: whatever was on screen may be old. Read; never re-send.
    this.hello = h;
    this.problem = apiProblem(h);
    this.current = false;
    this.drop('the page connected again');
    this.forget();
    this.last = null;
    this.progress = [];
    this.unread = true;
  }

  onNote(n: Notification): void {
    if (n.topic === 'objects') return;
    else if (n.topic === 'console') this.drop('G-code was run');
    else if (n.topic !== 'event') return;
    else if (n.data.progress === 'resonance') {
      const m = this.addProgress(n.data.message);
      const f = this.announced && lineFigures(m);
      if (this.announced && f) this.noteDifferences(this.announced.axis, this.announced.check, f);
    } else if (/^resonance\.apply: [XY] /.test(n.data.message)) {
      // Every client's apply, with its axis (`daemon.queue_running` has
      // none); a refused apply says nothing and changed nothing.
      this.applying(n.data.message.charAt('resonance.apply: '.length) === 'X' ? 'x' : 'y');
    } else if (/^(config reload: a new config applies|session ended)/.test(n.data.message)) {
      this.drop('the config was reloaded or the session ended');
      this.forget();
      void this.readLast();
    }
  }

  /** One progress line; returned without its operation. */
  private addProgress(message: string): string {
    const m = message.replace(/^resonance: /, '');
    // A new run starts with its pre-flight line; "ended: …" closes one.
    if (/^[XY]: sweep /.test(m)) {
      this.progress = [m];
      this.over = false;
    } else this.progress = [...this.progress, m];
    return m;
  }

  private noteDifferences(axis: Axis, announced: Figures, ran: Figures): void {
    const d = differences(announced, ran);
    this.differs = { ...this.differs, [axis]: d.length ? d : null };
  }

  private onObjects(): void {
    this.refused = this.store.error;
    if (!this.store.live) this.current = false;
    else if (this.store.view.narrow(RESONANCE_WANT) !== this.looked) {
      // Another part may follow the same objects with fewer fields.
      this.looked = this.store.view.narrow(RESONANCE_WANT);
      const d = seen(this.looked);
      if (d) this.setState(d);
    }
    // The results are read after the state, so a run that ended before it
    // is not missed; also when the subscription is refused.
    if (this.unread && this.link === 'open' && (this.store.live || this.store.error !== null)) {
      this.unread = !this.store.live;
      void this.readLast();
    }
  }

  private setState(d: Seen): void {
    const prev = this.state;
    this.state = d;
    if (!this.current) {
      this.current = true;
      if (this.note === LOST_NOTE) this.note = null;
    }
    const m = d.machine;
    const running = d.running;
    if (d.session !== 'up' || !m) {
      this.drop('the daemon had no machine');
      this.forget();
    } else if (!m.state.startsWith('ready')) {
      this.drop(`the machine was ${m.state}`);
      this.cap = null;
      this.band = null;
    } else if (jobBlocks(d)) this.drop('a print started');
    // An apply is left to its event, which names the axis.
    else if (running && running !== 'resonance.apply' && !HARMLESS.includes(running)) this.drop(`the daemon ran ${running}`);
    else if (prev?.machine && moved(prev.machine, m)) this.drop('the toolhead moved or its homing changed');
    if (!prev) return;
    // Anything that can change or clear the results: read them again.
    const ran = prev.running;
    if (ran === MEASURE && running !== MEASURE) this.over = true;
    else if (running === MEASURE && ran !== MEASURE && this.over) this.progress = [];
    if (
      (ran !== null && ran !== running && !HARMLESS.includes(ran)) ||
      prev.session !== d.session ||
      prev.summary !== d.summary ||
      prev.machine?.state !== m?.state
    ) {
      void this.readLast();
    }
  }

  /** `resonance.last`; calls made while one is in flight give one more. */
  readLast(): Promise<void> {
    if (this.reading) {
      this.again = true;
      return this.reading;
    }
    this.reading = this.drain();
    return this.reading;
  }

  private async drain(): Promise<void> {
    do {
      this.again = false;
      try {
        this.setLast(await this.client.call('resonance.last', {}));
      } catch {
        // Read again on the next connection.
      }
    } while (this.again);
    this.reading = null;
  }

  private setLast(l: ResonanceLastResult): void {
    const was = this.last;
    this.last = l;
    if (was && AXES.some((a) => l[a].cleared && !was[a].cleared)) {
      this.drop('the daemon cleared its results');
      this.forget();
    }
  }

  /** Save the samples of the axis's latest sweep as a CSV file, as
   *  `ks resonance save` writes it. */
  async saveSamples(a: Axis): Promise<void> {
    if (this.saving) return;
    this.saving = true;
    this.saveError = { ...this.saveError, [a]: null };
    try {
      download(`resonance-${a}.csv`, await sweepCsv(this.client, a));
    } catch (e) {
      this.saveError = { ...this.saveError, [a]: describe(e) };
    } finally {
      this.saving = false;
    }
  }

  private fail(e: unknown): string | null {
    if (e instanceof ApiFailure && e.code === 'busy') this.note = BUSY_NOTE;
    else if (e instanceof ApiFailure && e.code === 'io' && this.link !== 'open') this.note = LOST_NOTE;
    else return describe(e);
    return null;
  }

  /** Why this page's own moves (homing, to the middle) cannot start now,
   *  or null. */
  get moveWhy(): string | null {
    if (this.blocked) return this.blocked;
    if (this.state?.running) return `${this.state.running} is running`;
    return this.pending !== null ? 'A request is in flight' : null;
  }

  private async move(method: 'machine.home' | 'machine.jog', params: { axes: string[] } & Partial<Record<Axis | 'z', number>>): Promise<void> {
    this.pending = method;
    this.note = null;
    this.failure = null;
    const { axes, ...by } = params;
    try {
      if (method === 'machine.home') await this.client.call(method, { axes });
      else await this.client.call(method, by);
    } catch (e) {
      this.failure = this.fail(e);
    } finally {
      this.pending = null;
    }
  }

  async home(axis: Axis): Promise<void> {
    if (this.moveWhy === null) await this.move('machine.home', { axes: [axis] });
  }

  /** The relative jog to the middle of the travel, for X and Y as far as
   *  they are homed; null: there already, or not known. Z stays. */
  get toMiddle(): Partial<Record<Axis, number>> | null {
    const m = this.state?.machine;
    const mid = this.state?.middle;
    if (!m || !mid) return null;
    const by: Partial<Record<Axis, number>> = {};
    AXES.forEach((a, i) => {
      const p = m.position[i];
      if (m.homed[i] && p !== null && Math.abs(mid[a] - p) > 0.01) by[a] = mid[a] - p;
    });
    return Object.keys(by).length ? by : null;
  }

  /** The nozzle's height as far as Z is homed, mm; null: not known. */
  get z(): number | null {
    const m = this.state?.machine;
    return m?.homed[2] ? m.position[2] : null;
  }

  /** Raise Z by `RAISE_BY`; the daemon refuses a move past the travel. */
  async raise(): Promise<void> {
    if (this.moveWhy === null && this.live && this.z !== null) await this.move('machine.jog', { axes: [], z: RAISE_BY });
  }

  async moveToMiddle(): Promise<void> {
    const by = this.toMiddle;
    if (this.moveWhy === null && this.live && by) await this.move('machine.jog', { axes: [], ...by });
  }

  /** `resonance.check` for an axis with the form's parameters. */
  async check(axis: Axis): Promise<void> {
    const p = this.params(axis);
    if (this.pending !== null || typeof p === 'string' || this.blockedMeasure !== null || this.unavailableWhy(axis) !== null) return;
    this.pending = 'resonance.check';
    this.note = null;
    this.failure = null;
    this.dropOne(axis, '');
    this.dropped = { ...this.dropped, [axis]: null };
    const epoch = this.epoch[axis];
    try {
      const r = await this.client.call('resonance.check', p);
      if (epoch !== this.epoch[axis]) {
        this.dropped = { ...this.dropped, [axis]: 'the machine changed while it was being checked' };
        return;
      }
      // A figure that is not a number could not be sent back: no check.
      if (![r.band[0], r.band[1], r.max_accel].every(Number.isFinite)) {
        this.checks = { ...this.checks, [axis]: { params: p, result: null, error: "the daemon's range or acceleration is not a number" } };
        return;
      }
      this.checks = { ...this.checks, [axis]: { params: p, result: r, error: null } };
      clearTimeout(this.expiry[axis]?.timer);
      const age = `it was older than ${CHECK_TTL_MS / 1000} s`;
      this.expiry[axis] = { at: Date.now(), timer: setTimeout(() => this.dropOne(axis, age), CHECK_TTL_MS) };
      if (p.max_accel === undefined) this.cap = r.max_accel;
      if (p.f_min === undefined && p.f_max === undefined) this.band = r.band;
    } catch (e) {
      const m = this.fail(e);
      this.checks = { ...this.checks, [axis]: m === null ? null : { params: p, result: null, error: m } };
    } finally {
      this.pending = null;
    }
  }

  /** `resonance.measure`: only from its button, only after a passing check
   *  of the same parameters, one at a time. It sends the check's range and
   *  acceleration, not the form's. */
  async measure(axis: Axis): Promise<void> {
    // Timers are late in a hidden tab: look at the age here too.
    if (Date.now() - (this.expiry[axis]?.at ?? 0) >= CHECK_TTL_MS) this.dropOne(axis, `it was older than ${CHECK_TTL_MS / 1000} s`);
    const ok = this.passedCheck(axis);
    if (this.pending !== null || this.blockedMeasure !== null || this.unavailableWhy(axis) !== null || !ok) return;
    this.pending = MEASURE;
    this.measuring = axis;
    this.announced = { axis, check: ok };
    this.drop('a measurement was started');
    // Using a check is not news about the axis it was for.
    this.dropped = { ...this.dropped, [axis]: null };
    this.note = null;
    this.failure = null;
    this.progress = [];
    this.measureError = { ...this.measureError, [axis]: null };
    this.applied = { ...this.applied, [axis]: null };
    this.differs = { ...this.differs, [axis]: null };
    try {
      const r = await this.client.call('resonance.measure', { axis, f_min: ok.band[0], f_max: ok.band[1], max_accel: ok.max_accel, ...(ok.accel_per_hz === undefined ? {} : { accel_per_hz: ok.accel_per_hz }), ...(ok.glide_distance === undefined ? {} : { glide_distance: ok.glide_distance }), ...(ok.glide_accel === undefined ? {} : { glide_accel: ok.glide_accel }) });
      this.noteDifferences(axis, ok, r.check);
    } catch (e) {
      const m = this.fail(e);
      if (m !== null) this.measureError = { ...this.measureError, [axis]: m };
    } finally {
      this.pending = null;
      this.measuring = null;
      this.announced = null;
    }
    // The result (or the run's refusal) is the daemon's to keep.
    await this.readLast();
  }

  /** `resonance.apply` for an axis: one call per click. */
  async apply(axis: Axis, shaper: string): Promise<void> {
    if (this.pending !== null || this.blocked !== null) return;
    this.pending = 'resonance.apply';
    this.note = null;
    this.failure = null;
    this.applied = { ...this.applied, [axis]: null };
    this.applying(axis);
    try {
      const r = await this.client.call('resonance.apply', { axis, shaper });
      this.applied = { ...this.applied, [axis]: { ok: r, error: null } };
    } catch (e) {
      const m = this.fail(e);
      if (m !== null) this.applied = { ...this.applied, [axis]: { ok: null, error: m } };
      // The refusal may be because the result is gone.
      void this.readLast();
    } finally {
      this.pending = null;
    }
  }

  /** Stop the running measurement (`machine.abort`): not held back by the
   *  request in flight, only by the link. */
  async abort(): Promise<void> {
    if (this.link !== 'open') return;
    try {
      await this.client.call('machine.abort', {});
    } catch (e) {
      this.failure = `machine.abort: ${describe(e)}`;
    }
  }
}
