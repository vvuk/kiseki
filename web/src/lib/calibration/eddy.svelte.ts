// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The eddy-probe calibration procedure on the calibration page
// (docs/eddy-calibration-daemon-proposal.md, sections 4, 5, 9 and 15).
//
// The step comes from the daemon's state document, never from this page's
// history, so a reloaded page or a second browser lands on the right step.
// `eddy.jog`, `eddy.accept` and `eddy.reset-jog` are sent once per click
// with the session and jog count of the state on screen, and are never
// sent again by the page (not after a `stale` answer, not after a lost
// connection): the page reads the state again and the user presses again.
import { ApiClient, ApiFailure, apiProblem, type Handlers, type Link } from '../api/client';
import type { EddyAcceptResult, EddyState, EddyStatusResult, Hello, Method, Methods, Notification, StateDoc } from '../api/types';

/** The steps of the procedure (section 9's table). */
export type EddyStep =
  /** No eddy probe in the config, or no machine. */
  | 'none'
  /** Check the probe, home X/Y, start. Also after a closed session. */
  | 'check'
  /** Session open, nothing jogged yet: only "Up 1 mm". */
  | 'direction'
  /** This page's up jog ran: "Did it go up?" */
  | 'confirm'
  /** Jog down onto the paper, accept. */
  | 'lower'
  /** The accept's sweep is running. */
  | 'sweeping'
  /** The last accept's report (until "Done" or the next start). */
  | 'result';

/** Fixed jog buttons (mm; negative is down), section 9 step 4. */
export const JOGS: readonly number[] = [-5, -2, -1, -0.1, -0.02, 0.1];

/** The direction check's jog. */
export const UP_FIRST = 1;

/** A button's words: "Down 0.1 mm", "Up 1 mm". */
export function jogLabel(mm: number): string {
  return `${mm < 0 ? 'Down' : 'Up'} ${Math.abs(mm)} mm`;
}

/** What the page itself remembers (lost on reload, by design). */
export interface Local {
  /** The session and jog count right after this page's direction jog:
   *  the "Did it go up?" question is open while the state still shows them. */
  upJog: { session: number; jogs: number } | null;
  /** The user dismissed the result shown ("Done"). */
  resultDone: boolean;
}

/** The step for a state document's `eddy` object. */
export function eddyStep(e: EddyState | null | undefined, local: Local): EddyStep {
  if (!e) return 'none';
  const s = e.session;
  if (s) {
    if (s.step === 'sweeping') return 'sweeping';
    if (s.jogs === 0) return 'direction';
    if (local.upJog && local.upJog.session === s.id && local.upJog.jogs === s.jogs) return 'confirm';
    return 'lower';
  }
  if (e.last_result && !local.resultDone) return 'result';
  return 'check';
}

/** Said when the daemon answers `stale`. */
export const STALE_NOTE = 'The page was out of date, so nothing moved. The state has been read again: check it and press again.';
/** Said when the daemon answers `busy`. */
export const BUSY_NOTE = 'Something else is running on the daemon, so nothing moved. Wait for it to finish and press again.';
/** Said when the connection was lost with a request in flight. */
export const LOST_NOTE =
  'The connection to the daemon was lost while a request was in flight; it was not sent again. Check the state and the reading, then press again if needed.';

export class EddyCalView {
  client: ApiClient;
  link = $state<Link>('connecting');
  attempt = $state(0);
  hello = $state.raw<Hello | null>(null);
  problem = $state<string | null>(null);
  state = $state.raw<StateDoc | null>(null);
  /** A request of this procedure is in flight (or the state is being read
   *  again after it): every session button is disabled. */
  pending = $state<Method | null>(null);
  /** A short, non-error note (stale, busy, lost connection). */
  note = $state<string | null>(null);
  /** The last refusal or failure, shown until the next action. */
  failure = $state<string | null>(null);
  status = $state.raw<EddyStatusResult | null>(null);
  accepted = $state.raw<EddyAcceptResult | null>(null);
  local = $state<Local>({ upJog: null, resultDone: false });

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
    return eddyStep(this.eddy, this.local);
  }

  /** Whether the session buttons may be pressed now. */
  get ready(): boolean {
    return this.link === 'open' && !this.problem && this.pending === null;
  }

  onHello(h: Hello): void {
    // A new connection: whatever was on screen may be old. Read the state;
    // never re-send anything.
    this.hello = h;
    this.problem = apiProblem(h);
    void this.reread();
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
      this.local.resultDone = false;
      this.accepted = null;
    }
  }

  /** Read the state document now (after stale, a reply or a reconnect). */
  async reread(): Promise<void> {
    try {
      this.setState(await this.client.call('state.get', {}));
    } catch {
      // The subscription brings it when the link is back.
    }
  }

  /** Send `method` once; the answer decides what is shown. The buttons stay
   *  disabled until the answer and a fresh state are in. */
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
      if (e instanceof ApiFailure && e.code === 'stale') {
        this.note = STALE_NOTE;
        await this.reread();
      } else if (e instanceof ApiFailure && e.code === 'busy') {
        this.note = BUSY_NOTE;
      } else if (e instanceof ApiFailure && e.code === 'io' && this.link !== 'open') {
        this.note = LOST_NOTE;
      } else {
        this.failure = `${method}: ${describe(e)}`;
        await this.reread();
      }
      return null;
    } finally {
      this.pending = null;
    }
  }

  checkProbe(): Promise<unknown> {
    return this.act('eddy.status', {}).then((r) => {
      if (r) this.status = r;
    });
  }

  enable(): Promise<unknown> {
    return this.act('machine.enable', {});
  }

  home(axes: string[]): Promise<unknown> {
    return this.act('machine.home', { axes });
  }

  begin(): Promise<unknown> {
    this.local.resultDone = true;
    this.accepted = null;
    return this.act('eddy.start', {});
  }

  /** One jog of `mm` from the session and count on screen. */
  async jog(mm: number): Promise<void> {
    const s = this.eddy?.session;
    if (!s) return;
    // The direction jog: the question is asked as soon as the state shows
    // the jog (the state topic can be ahead of the answer), and dropped
    // when the jog did not run.
    const first = mm === UP_FIRST && s.jogs === 0;
    if (first) this.local.upJog = { session: s.id, jogs: s.jogs + 1 };
    const r = await this.act('eddy.jog', { mm, session: s.id, jogs: s.jogs });
    if (first) this.local.upJog = r ? { session: s.id, jogs: r.jogs } : null;
  }

  /** "Did it go up?" yes. */
  wentUp(): void {
    this.local.upJog = null;
  }

  /** "Did it go up?" no: the direction is wrong; stop everything. */
  wentDown(): Promise<unknown> {
    this.local.upJog = null;
    return this.estop();
  }

  async accept(): Promise<void> {
    const s = this.eddy?.session;
    if (!s) return;
    this.local.resultDone = false;
    const r = await this.act('eddy.accept', { session: s.id, jogs: s.jogs });
    if (r) this.accepted = r;
  }

  abort(): Promise<unknown> {
    return this.act('eddy.abort', {});
  }

  /** Reset the jog budget from the view on screen (after a confirmation). */
  resetBudget(): Promise<unknown> {
    const e = this.eddy;
    if (!e) return Promise.resolve(null);
    const s = e.session;
    return this.act('eddy.reset-jog', {
      confirm: 'nozzle-clear',
      session: s?.id ?? null,
      jogs: s?.jogs ?? null,
      down: e.budget.down,
      up: e.budget.up,
    });
  }

  /** Leave the result. */
  done(): void {
    this.local.resultDone = true;
    this.accepted = null;
  }

  /** Stop the sweep (`machine.abort`): sent even while the accept is in
   *  flight, so not through `act`. */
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
