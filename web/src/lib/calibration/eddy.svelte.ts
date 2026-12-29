// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The eddy-probe calibration procedure on the calibration page (user
// decision 2026-12-02, ksk-nbu7): start, move the nozzle down to the bed
// with force-move buttons, confirm; the calibration moves run and the
// result is shown.
//
// The step comes from the daemon's objects (`calibration.eddy`), never
// from this page's history, so a reloaded page or a second browser lands
// on the right step. Every click sends one request and the page never
// sends it again (not after a lost connection): the new connection
// subscribes again and the user presses again. An answer never comes
// before the objects it changed (the daemon sends this connection's delta
// first), so nothing is read again after a request.
//
// It runs on the app's one connection (`App`): its wants join the app's
// subscription while the page is open.
import { SENDING_WHY } from '../control/controls';
import { ApiFailure, apiProblem, type ApiClient, type Link } from '../api/client';
import { NO_OBJECTS, type ObjectStore, type Objects, type Want } from '../api/objects';
import type { DaemonObj, EddyAcceptResult, ConfigObj, EddyCalibrationObj, Hello, MachineObj, Method, Methods, ToolheadObj } from '../api/types';
import { RAISED_Z } from '../control/homing';
import type { App } from '../shell/app.svelte';

/** The steps of the procedure. */
export type EddyStep =
  /** No eddy probe in the config, or no machine. */
  | 'none'
  /** Move the sensor over the bed, start. Also after a closed session. */
  | 'start'
  /** Session open: move the nozzle down to the bed, confirm. */
  | 'lower'
  /** The calibration moves are running. */
  | 'sweeping'
  /** The last accept's report (until "Done" or the next start). */
  | 'result';

/** The Z buttons, mm: the first row up, the second the same distances down. */
export const Z_UP: readonly number[] = [0.05, 0.1, 0.25, 0.5, 1, 5, 10, 25];
export const Z_DOWN: readonly number[] = Z_UP.map((d) => -d);

/** A Z button's words: "+0.05", "-25". */
export function zLabel(mm: number): string {
  return `${mm > 0 ? '+' : '-'}${Math.abs(mm)}`;
}

/** The objects the eddy procedure follows. */
export const EDDY_WANT: Want = { daemon: null, machine: null, toolhead: null, config: null, 'calibration.eddy': null, gcode_offset: null, 'probes.*': null };

/** The step for the `calibration.eddy` object (null without an eddy probe
 *  or a machine). `resultDone`: the user dismissed the result shown. */
export function eddyStep(e: Pick<EddyCalibrationObj, 'session' | 'last_result'> | null | undefined, resultDone: boolean): EddyStep {
  if (!e) return 'none';
  const s = e.session;
  if (s) return s.step === 'sweeping' ? 'sweeping' : 'lower';
  if (e.last_result && !resultDone) return 'result';
  return 'start';
}

/** Said when the daemon answers `busy`. */
export const BUSY_NOTE = 'The daemon is busy, so nothing moved. Wait for it to finish and press again.';
/** Said when the connection was lost with a request in flight. */
export const LOST_NOTE =
  'The connection to the daemon was lost while a request was in flight; it was not sent again. Check the nozzle, then press again if needed.';

export class EddyCalView {
  client: ApiClient;
  link = $state<Link>('connecting');
  attempt = $state(0);
  hello = $state.raw<Hello | null>(null);
  problem = $state<string | null>(null);
  /** The objects followed (replaced on every change). */
  objs = $state.raw<Objects>(NO_OBJECTS);
  store: ObjectStore;
  /** The store's `live` and `error`, mirrored as state: the store's own
   *  fields are plain, so a page reading only them would not update. */
  private storeLive = $state(false);
  private storeError = $state<string | null>(null);
  /** Page time (ms) of the last change of the objects. */
  changedAt = $state(0);
  /** Page time (ms) the shown reading arrived; null when it was there
   *  before this page subscribed (its age is not known). */
  readingAt = $state<number | null>(null);
  /** A request other than a Z move is in flight: the buttons wait. */
  pending = $state<Method | null>(null);
  /** Z moves sent and not yet answered (each click is one queued move). */
  moving = $state(0);
  /** A short, non-error note (busy, lost connection). */
  note = $state<string | null>(null);
  /** The last refusal or failure, shown until the next action. */
  failure = $state<string | null>(null);
  accepted = $state.raw<EddyAcceptResult | null>(null);
  resultDone = $state(false);

  private detach: (() => void) | null = null;

  constructor(
    readonly app: App,
    private now: () => number = () => Date.now(),
  ) {
    this.client = app.client;
    this.store = app.store;
  }

  /** Join the app's connection: the wants, then its hello and objects. */
  start(): void {
    if (this.detach) return;
    this.detach = this.app.attach(
      {
        hello: (h) => this.onHello(h),
        change: () => {
          this.link = this.app.link;
          this.attempt = this.app.attempt;
        },
        objects: () => this.onObjects(),
      },
      EDDY_WANT,
    );
  }

  stop(): void {
    this.detach?.();
    this.detach = null;
  }

  /** The eddy calibration object; null without an eddy probe or a
   *  machine. */
  get eddy(): EddyCalibrationObj | null {
    const e = this.objs.get<EddyCalibrationObj>('calibration.eddy');
    return e?.probe != null ? e : null;
  }

  get daemon(): DaemonObj | null {
    return this.objs.get<DaemonObj>('daemon');
  }

  /** The machine; null while none is up. */
  get machine(): MachineObj | null {
    const m = this.objs.get<MachineObj>('machine');
    return m?.state != null ? m : null;
  }

  get toolhead(): ToolheadObj | null {
    return this.objs.get<ToolheadObj>('toolhead');
  }

  /** The middle of the X and Y travel (mm), from the config's axis
   *  limits; null while they are not known. */
  get centre(): { x: number; y: number } | null {
    const a = this.objs.get<ConfigObj>('config')?.axes;
    if (!a || a.x.min == null || a.x.max == null || a.y.min == null || a.y.max == null) return null;
    return { x: (a.x.min + a.x.max) / 2, y: (a.y.min + a.y.max) / 2 };
  }

  /** Why Move to centre cannot be pressed (null: it can). Z stays. */
  get centreWhy(): string | null {
    const th = this.toolhead;
    if (!this.linked) return 'Not connected';
    if (!this.ready) return SENDING_WHY;
    // The jog is relative to the position shown: only from current values.
    if (!this.live) return 'The values are not live';
    if (this.daemon?.summary !== 'idle') return `The daemon is ${this.daemon?.summary ?? 'not known'}: moves need it idle`;
    if (!th || !th.homed.x || !th.homed.y) return 'X and Y are not homed: home them first';
    if (!this.centre) return 'The axis limits are not known';
    if (th.live_position.x == null || th.live_position.y == null) return 'The toolhead position is not known';
    return null;
  }

  /** Move X and Y to the middle of the travel; Z stays. One relative
   *  jog from the live position (the daemon checks the limits). */
  async moveToCentre(): Promise<void> {
    const c = this.centre;
    const p = this.toolhead?.live_position;
    if (this.centreWhy !== null || !c || !p || p.x == null || p.y == null) return;
    await this.act('machine.jog', { x: c.x - p.x, y: c.y - p.y });
  }

  /** Why Z cannot be raised to a safe height (null: it can). */
  get raiseWhy(): string | null {
    const th = this.toolhead;
    if (!this.linked) return 'Not connected';
    if (!this.ready) return SENDING_WHY;
    if (!this.live) return 'The values are not live';
    if (this.daemon?.summary !== 'idle') return `The daemon is ${this.daemon?.summary ?? 'not known'}: moves need it idle`;
    if (!th?.homed.z || th.live_position.z == null) return 'Z is not homed';
    return th.live_position.z < RAISED_Z ? null : 'Z is high enough';
  }

  /** Raise Z to `RAISED_Z`: only ever upwards. */
  async raise(): Promise<void> {
    const z = this.toolhead?.live_position.z;
    if (this.raiseWhy !== null || z == null) return;
    await this.act('machine.jog', { z: RAISED_Z - z });
  }

  /** Seconds between the reading's arrival and the last change seen;
   *  null when not known. */
  get readingAge(): number | null {
    if (this.readingAt === null || this.eddy?.last_reading_t_s == null) return null;
    return (this.changedAt - this.readingAt) / 1000;
  }

  get step(): EddyStep {
    return eddyStep(this.eddy, this.resultDone);
  }

  /** Abort, emergency stop: only the link matters. */
  get linked(): boolean {
    return this.link === 'open' && !this.problem;
  }

  /** Whether the buttons may be pressed now. */
  get ready(): boolean {
    return this.linked && this.pending === null;
  }

  /** The values shown are current: the connection is open and the
   *  store's subscription is live and not refused. */
  get live(): boolean {
    return this.link === 'open' && this.storeLive && this.storeError === null;
  }

  /** Why the values are not current (`null` when they are): reconnecting,
   *  updating after a re-subscribe, or the subscription refused. */
  get staleWhy(): string | null {
    if (this.live) return null;
    if (this.link !== 'open') return 'reconnecting to the daemon';
    if (this.storeError) return this.storeError;
    return 'waiting for the current values';
  }

  onHello(h: Hello): void {
    // A new connection: whatever was on screen may be old. Subscribe
    // again (the buttons wait for the values); never re-send anything.
    this.hello = h;
    this.problem = apiProblem(h);
    if (this.pending === null) this.pending = 'objects.subscribe';
  }

  private onObjects(): void {
    this.storeLive = this.store.live;
    this.storeError = this.store.error;
    if (this.store.live && this.pending === 'objects.subscribe') this.pending = null;
    // Only what this page's want has been answered for (an object some
    // other part follows with fewer fields is absent until then).
    const view = this.store.view.narrow(EDDY_WANT);
    if (view === this.objs) return;
    // A snapshot (a subscribe answer) never tells a reading's age: the
    // reading was already there when the page subscribed.
    const first = this.objs.generation === null || view.snapshot;
    const prev = this.eddy;
    this.objs = view;
    this.changedAt = this.now();
    const e = this.eddy;
    if (e?.last_reading_t_s !== prev?.last_reading_t_s) this.readingAt = first || e?.last_reading_t_s == null ? null : this.changedAt;
    const s = e?.session ?? null;
    const p = prev?.session ?? null;
    // A new session (here or elsewhere) shows its own result later.
    if (s && (!p || p.id !== s.id)) {
      this.resultDone = false;
      this.accepted = null;
    }
  }

  private fail(method: Method, e: unknown): void {
    if (e instanceof ApiFailure && e.code === 'busy') this.note = BUSY_NOTE;
    else if (e instanceof ApiFailure && e.code === 'io' && this.link !== 'open') this.note = LOST_NOTE;
    else this.failure = `${method}: ${describe(e)}`;
  }

  /** Send `method` once; the buttons wait for the answer (the objects it
   *  changed arrive before it). */
  private async act<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result'] | null> {
    if (this.pending !== null) return null;
    this.pending = method;
    this.note = null;
    this.failure = null;
    try {
      return await this.client.call(method, params);
    } catch (e) {
      this.fail(method, e);
      return null;
    } finally {
      this.pending = null;
    }
  }

  home(axes: string[]): Promise<unknown> {
    return this.act('machine.home', { axes });
  }

  async begin(): Promise<void> {
    const r = await this.act('eddy.start', {});
    if (r) {
      this.resultDone = true;
      this.accepted = null;
    }
  }

  /** One force-move of Z by `mm` (negative is down). Clicks queue on the
   *  daemon in order, each one move; a failure shows and stops nothing
   *  already queued (Abort or the emergency stop do). */
  async moveZ(mm: number): Promise<void> {
    if (!this.ready || !this.eddy?.session) return;
    this.note = null;
    this.failure = null;
    this.moving += 1;
    try {
      await this.client.call('machine.force_move', { z: mm });
    } catch (e) {
      this.fail('machine.force_move', e);
    } finally {
      this.moving -= 1;
    }
  }

  /** The nozzle touches the bed: run the calibration moves. */
  async accept(): Promise<void> {
    const s = this.eddy?.session;
    if (!s || this.moving > 0) return;
    this.resultDone = false;
    const r = await this.act('eddy.accept', { session: s.id });
    if (r) this.accepted = r;
  }

  /** End the session. Not held back by a request in flight, only by the
   *  link. */
  async abort(): Promise<void> {
    if (!this.linked) return;
    this.failure = null;
    this.note = null;
    try {
      await this.client.call('eddy.abort', {});
    } catch (e) {
      this.failure = `eddy.abort: ${describe(e)}`;
    }
  }

  /** Leave the result. */
  done(): void {
    this.resultDone = true;
    this.accepted = null;
  }

  /** Stop the calibration moves (`machine.abort`): sent while the accept
   *  is in flight, so not through `act`. */
  async stopSweep(): Promise<void> {
    try {
      await this.client.call('machine.abort', {});
    } catch (e) {
      this.failure = `machine.abort: ${describe(e)}`;
    }
  }
}

function describe(e: unknown): string {
  if (e instanceof ApiFailure) return `${e.code}: ${e.message}`;
  return e instanceof Error ? e.message : String(e);
}
