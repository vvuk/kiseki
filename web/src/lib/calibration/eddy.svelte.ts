// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The eddy-probe calibration procedure on the calibration page (user
// decision 2026-12-02, ksk-nbu7): start, move the nozzle down to the bed
// with force-move buttons, confirm; the calibration moves run and the
// result is shown.
//
// The step comes from the daemon's state document, never from this page's
// history, so a reloaded page or a second browser lands on the right step.
// Every click sends one request and the page never sends it again (not
// after a lost connection): the page reads the state again and the user
// presses again.
import { ApiClient, ApiFailure, apiProblem, type Handlers, type Link } from '../api/client';
import type { EddyAcceptResult, EddyState, Hello, Method, Methods, Notification, StateDoc } from '../api/types';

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

/** The step for a state document's `eddy` object. `resultDone`: the user
 *  dismissed the result shown. */
export function eddyStep(e: EddyState | null | undefined, resultDone: boolean): EddyStep {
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
  state = $state.raw<StateDoc | null>(null);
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

  constructor(make: (h: Handlers) => ApiClient = (h) => new ApiClient(h)) {
    this.client = make({
      hello: (h) => this.onHello(h),
      note: (n) => this.onNote(n),
      change: () => {
        this.link = this.client.link;
        this.attempt = this.client.attempt;
      },
    });
  }

  start(): void {
    this.client.subscribe(['state']);
    this.client.start();
  }

  stop(): void {
    this.client.stop();
  }

  get eddy(): EddyState | null {
    return this.state?.eddy ?? null;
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

  onHello(h: Hello): void {
    // A new connection: whatever was on screen may be old. Read the state;
    // never re-send anything.
    this.hello = h;
    this.problem = apiProblem(h);
    if (this.pending === null) this.pending = 'state.get';
    void this.reread().finally(() => {
      if (this.pending === 'state.get') this.pending = null;
    });
  }

  onNote(n: Notification): void {
    if (n.topic === 'state') this.setState(n.data);
  }

  private setState(d: StateDoc): void {
    const prev = this.state?.eddy?.session ?? null;
    this.state = d;
    const s = d.eddy?.session ?? null;
    // A new session (here or elsewhere) shows its own result later.
    if (s && (!prev || prev.id !== s.id)) {
      this.resultDone = false;
      this.accepted = null;
    }
  }

  async reread(): Promise<void> {
    try {
      this.setState(await this.client.call('state.get', {}));
    } catch {
      // The subscription brings it when the link is back.
    }
  }

  private fail(method: Method, e: unknown): void {
    if (e instanceof ApiFailure && e.code === 'busy') this.note = BUSY_NOTE;
    else if (e instanceof ApiFailure && e.code === 'io' && this.link !== 'open') this.note = LOST_NOTE;
    else this.failure = `${method}: ${describe(e)}`;
  }

  /** Send `method` once; the buttons wait for the answer and a fresh state. */
  private async act<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result'] | null> {
    if (this.pending !== null) return null;
    this.pending = method;
    this.note = null;
    this.failure = null;
    try {
      const r = await this.client.call(method, params);
      await this.reread();
      return r;
    } catch (e) {
      this.fail(method, e);
      await this.reread();
      return null;
    } finally {
      this.pending = null;
    }
  }

  enable(): Promise<unknown> {
    return this.act('machine.enable', {});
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
      await this.reread();
    } catch (e) {
      this.failure = `eddy.abort: ${describe(e)}`;
      if (this.linked) await this.reread();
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

  async estop(): Promise<void> {
    try {
      await this.client.call('estop', {});
    } catch (e) {
      this.failure = `estop: ${describe(e)}`;
    }
  }
}

function describe(e: unknown): string {
  if (e instanceof ApiFailure) return `${e.code}: ${e.message}`;
  return e instanceof Error ? e.message : String(e);
}
