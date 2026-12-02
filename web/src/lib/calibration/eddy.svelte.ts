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
  /** Jogs ran in the session but this page holds no confirmation that Z went
   *  up: "Did Z go up on the Up jog?" (whoever sent the jog). */
  | 'confirm'
  /** The user said Z went down: the session is being ended, nothing else. */
  | 'wrong'
  /** Jog down onto the paper, accept. */
  | 'lower'
  /** The accept's sweep is running. */
  | 'sweeping'
  /** The last accept's report (until "Done" or the next start). */
  | 'result';

/** The jog buttons by group (mm; negative is down), section 9 step 4. Down
 *  is offered only once this page holds the direction confirmation. */
export const JOG_UP: readonly number[] = [0.1, 1, 5];
/** Down, coarse: shown apart from the fine group, away from the primary position. */
export const JOG_COARSE: readonly number[] = [-1, -2, -5];
/** Down, fine: nearest the accept button. */
export const JOG_FINE: readonly number[] = [-0.1, -0.02];
/** Every jog button. */
export const JOGS: readonly number[] = [...JOG_UP, ...JOG_COARSE, ...JOG_FINE];

/** The direction check's jog. */
export const UP_FIRST = 1;

/** A button's words: "Down 0.1 mm", "Up 1 mm". */
export function jogLabel(mm: number): string {
  return `${mm < 0 ? 'Down' : 'Up'} ${Math.abs(mm)} mm`;
}

/** What the page itself remembers. */
export interface Local {
  /** The session the user said Z went down in (its end is requested; the
   *  page stays out of the jog step until the state shows it closed). */
  wrong: number | null;
  /** The user dismissed the result shown ("Done"). */
  resultDone: boolean;
}

/** The step for a state document's `eddy` object. `confirmed`: this page
 *  holds the confirmation that Z went up, for the open session. */
export function eddyStep(e: EddyState | null | undefined, local: Local, confirmed = false): EddyStep {
  if (!e) return 'none';
  const s = e.session;
  if (s) {
    if (s.step === 'sweeping') return 'sweeping';
    if (local.wrong === s.id) return 'wrong';
    if (s.jogs === 0) return 'direction';
    return confirmed ? 'lower' : 'confirm';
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

/** Where the direction confirmations are kept (the page's tab: a reload
 *  keeps them, another tab, browser or machine has none). */
export interface Store {
  getItem(k: string): string | null;
  setItem(k: string, v: string): void;
}
const STORE_KEY = 'kiseki.eddy.directionConfirmed';
const STORE_KEEP = 8;

function defaultStore(): Store {
  try {
    if (typeof sessionStorage !== 'undefined') return sessionStorage;
  } catch {
    // storage refused: confirmations last as long as the page.
  }
  const m: Record<string, string> = {};
  return { getItem: (k) => m[k] ?? null, setItem: (k, v) => void (m[k] = v) };
}

function load(store: Store): string[] {
  try {
    const v: unknown = JSON.parse(store.getItem(STORE_KEY) ?? '[]');
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
  } catch {
    return [];
  }
}

/** Said when the user answered that Z went down. */
export const WRONG_NOTE =
  'Z moved the wrong way: the Z direction is wrong. Set invert-direction for the Z stepper in the printer config, reload the config, and start again.';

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
  local = $state<Local>({ wrong: null, resultDone: false });
  /** Confirmed sessions (`instance:id`), from the page's storage. */
  confirmedKeys = $state<string[]>([]);
  /** The daemon time the result first showed on this page; null when it was
   *  already there when the page opened (the state carries no time of it). */
  resultAt = $state<number | null>(null);
  /** An `eddy.abort` is in flight. */
  aborting = $state(false);
  private store: Store;

  constructor(make: (h: Handlers) => ApiClient = (h) => new ApiClient(h), store: Store = defaultStore()) {
    this.store = store;
    this.confirmedKeys = load(store);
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

  /** Key of the open session in the confirmation store. */
  get sessionKey(): string | null {
    const s = this.eddy?.session;
    const i = this.hello?.instance;
    return s && i ? `${i}:${s.id}` : null;
  }

  /** This page holds the confirmation that Z went up for the open session. */
  get confirmed(): boolean {
    const k = this.sessionKey;
    return k !== null && this.confirmedKeys.includes(k);
  }

  get step(): EddyStep {
    return eddyStep(this.eddy, this.local, this.confirmed);
  }

  /** The safety controls ("No", Abort, Stop): only the link matters, not a
   *  request in flight. */
  get linked(): boolean {
    return this.link === 'open' && !this.problem;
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
    // The buttons wait for the state read (the pre-disconnect view is old).
    if (this.pending === null) this.pending = 'state.get';
    void this.reread().finally(() => {
      if (this.pending === 'state.get') this.pending = null;
    });
  }

  onNote(n: Notification): void {
    if (n.topic === 'state') this.setState(n.data);
  }

  private setState(d: StateDoc): void {
    const prevDoc = this.state;
    const prev = prevDoc?.eddy?.session ?? null;
    this.state = d;
    const s = d.eddy?.session ?? null;
    const r = d.eddy?.last_result ?? null;
    if (!r) this.resultAt = null;
    else if (prevDoc && !prevDoc.eddy?.last_result) this.resultAt = d.t_s;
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

  async begin(): Promise<void> {
    const r = await this.act('eddy.start', {});
    if (r) {
      this.local.resultDone = true;
      this.local.wrong = null;
      this.accepted = null;
    }
  }

  /** One jog of `mm` from the session and count on screen. Down jogs are
   *  refused here unless the direction is confirmed on this page. */
  async jog(mm: number): Promise<void> {
    const s = this.eddy?.session;
    if (!s) return;
    if (mm < 0 && !this.confirmed) return;
    await this.act('eddy.jog', { mm, session: s.id, jogs: s.jogs });
  }

  /** "Did Z go up?" yes: kept for this session in the page's storage. Never
   *  assumed from a lost reply, a reconnect or another page. */
  wentUp(): void {
    const k = this.sessionKey;
    if (!k || !this.ready) return;
    this.confirmedKeys = [...this.confirmedKeys.filter((x) => x !== k), k].slice(-STORE_KEEP);
    try {
      this.store.setItem(STORE_KEY, JSON.stringify(this.confirmedKeys));
    } catch {
      // the confirmation then lasts as long as the page.
    }
  }

  /** "Did Z go up?" no: the direction is wrong. The jog has finished, so
   *  the session is ended with `eddy.abort` (no latch); the page stays out
   *  of the jog step until the state shows it closed. */
  async wentDown(): Promise<void> {
    const s = this.eddy?.session;
    if (!s) return;
    this.local.wrong = s.id;
    await this.abort();
  }

  async accept(): Promise<void> {
    const s = this.eddy?.session;
    if (!s) return;
    this.local.resultDone = false;
    const r = await this.act('eddy.accept', { session: s.id, jogs: s.jogs });
    if (r) this.accepted = r;
  }

  /** End the session. A safety control: not held back by a request in
   *  flight (the jog may still be waiting), only by the link. */
  async abort(): Promise<void> {
    if (this.aborting || !this.linked) return;
    this.aborting = true;
    this.failure = null;
    this.note = null;
    try {
      await this.client.call('eddy.abort', {});
      await this.reread();
    } catch (e) {
      this.failure = `eddy.abort: ${describe(e)}`;
      if (this.linked) await this.reread();
    } finally {
      this.aborting = false;
    }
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
