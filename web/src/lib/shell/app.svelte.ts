// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The app's one connection to the daemon: one `ApiClient` (WebSocket
// `/api/ws`), one object store, the shared console and event log, and the
// request sender every tab and panel uses.
//
// Parts of the page attach to it (`attach`): each says which objects it
// wants (merged by the store into the one subscription) and gets the
// connection's hello, notifications, link changes and object changes.
// Detaching drops the wants, so a tab subscribes to what is on it.
//
// The request rules: one request per click, never re-sent (a lost answer
// is not retried), the methods in flight listed in `busy`, a refusal or a
// lost answer kept in `failures` (the banner) until dismissed or until
// the next request of the same method (another panel's click leaves it).
//
// A part's callback that throws is caught here: the other parts still
// hear the event, the socket's handler goes on, and the error goes to the
// panel the part was attached from (its frame shows it).
//
// What the top bar shows is only ever current: `live` (the link open and
// a snapshot of this connection applied) gates the state, the heaters,
// the devices and the fault banner; before the snapshot, after a refused
// subscribe and after `stop` (a log out: the link is `closed`) the top bar
// shows no printer state (`status.ts` `pill`).
import { feedStatusFor } from '../monitor/feed-status.svelte';
import { getContext, setContext } from 'svelte';
import { ApiClient, ApiFailure, apiProblem, type Handlers, type Link } from '../api/client';
import { jobStatus, NO_OBJECTS, ObjectStore, type Objects, type Want } from '../api/objects';
import type { ConsoleEntry, DaemonObj, Event, Hello, JobObj, JobStatus, Method, Methods, Notification, Summary } from '../api/types';
import { auth } from '../auth.svelte';
import { OnBed } from './on-bed.svelte';

/** The objects the shell follows (top bar and banner). */
export const SHELL_WANT: Want = {
  daemon: null,
  config: ['ok', 'file', 'errors'],
  machine: ['state', 'reason', 'release_in_s', 'fault_released'],
  // `kind` is asked unconditionally: the daemon serves this page, so the
  // two are one version and the field exists (a daemon without it would
  // refuse the subscribe; no fallback is kept for that).
  'heaters.*': ['temp', 'target', 'kind'],
  // Which heaters are a toolhead's (the chips' extruder colour).
  'toolheads.*': ['heater'],
  'devices.*': ['link_failed'],
  job: ['state', 'name', 'progress', 'remaining_s'],
};

/** Console lines and events kept. */
export const KEPT = 200;

/** Failures kept in the banner (the oldest goes first). */
export const KEPT_FAILURES = 6;

/** A request that did not work: `refused` (the daemon answered with an
 *  error, or an upload's HTTP refusal), `unanswered` (sent, the
 *  connection was lost before the answer: it may or may not have acted),
 *  `unsent` (no connection to send it on, or the input was refused here
 *  before sending). `method` is the method or the action (`upload NAME`). */
export interface Failure {
  kind: 'refused' | 'unanswered' | 'unsent';
  method: string;
  message: string;
}

/** A console row: a line with its outcome, or a refusal that never ran. */
export interface ConsoleRow {
  key: string;
  seq: number | null;
  t_s: number | null;
  line: string;
  output: string[];
  error: string | null;
  /** Sent from this page (other clients' lines are shown too). */
  mine: boolean;
  /** The entry's copy was cut on the daemon (a long line or output). */
  truncated: boolean;
}

/** What a part of the page hears of the connection. Every callback is
 *  optional; `objects` follows every change of the store (`objs`, its
 *  `live` or `error`), `event` only the events not seen before. */
export interface Port {
  hello?(h: Hello): void;
  note?(n: Notification): void;
  change?(): void;
  objects?(): void;
  event?(e: Event): void;
  /** This page sent an emergency stop. */
  estop?(): void;
}

export class App {
  client: ApiClient;
  store: ObjectStore;
  link = $state<Link>('connecting');
  attempt = $state(0);
  /** The link has been open since the last `start` (a "lost" connection
   *  needs one; before, it is "cannot connect"). */
  everOpen = $state(false);
  hello = $state.raw<Hello | null>(null);
  /** Why this page cannot use the daemon (an API version mismatch). */
  problem = $state<string | null>(null);
  /** The objects followed (replaced on every change). */
  objs = $state.raw<Objects>(NO_OBJECTS);
  /** The store's subscription is live (its snapshot of the wants in force
   *  is here) and not refused. */
  storeLive = $state(false);
  /** Why the store has no snapshot on this connection (a refused list or
   *  subscribe), or null. */
  storeError = $state<string | null>(null);
  /** A snapshot arrived on this connection. A want change (a panel added)
   *  subscribes again; the shell's values stay current meanwhile. */
  private snapped = $state(false);
  /** The store's look when this connection said hello. */
  private helloView: Objects | null = null;
  /** Methods with a request in flight. */
  busy = $state<string[]>([]);
  /** The refusals and failures of requests, oldest first, at most one per
   *  method (shown in the banner until dismissed, until the next request
   *  of that method, or until the machine is up again: `machineUp`). */
  failures = $state<Failure[]>([]);
  /** The event log (`event` topic; the daemon replays it to every new
   *  subscriber, so it is kept here, not in a panel). */
  events = $state.raw<Event[]>([]);
  /** The shared console (`console` topic, replayed the same way). */
  console = $state.raw<ConsoleRow[]>([]);
  /** The G-code lines this page sent that are not answered yet, oldest
   *  first (the daemon names a running one only as `gcode.run`). */
  lines = $state.raw<string[]>([]);
  /** The daemon refused to home or probe because the nozzle may rest on
   *  the bed: its words, until Z was lifted or homed. */
  readonly onBed = new OnBed();
  private started = false;
  /** The last live summary was of a machine that was not up (a fault, a
   *  reload or reconnect under way, no device), or the daemon restarted. */
  private machineDown = false;
  // Not state: who listens is no part of what is shown.
  // eslint-disable-next-line svelte/prefer-svelte-reactivity
  private ports = new Map<Port, ((e: unknown) => void) | null>();
  private owners = 0;
  private local = 0;
  /** Lines this page sent whose console entry has not arrived yet. */
  private sent: string[] = [];

  constructor(
    make: (h: Handlers) => ApiClient = (h) => new ApiClient(h),
    private authLost: () => void = () => auth.lost(),
  ) {
    this.client = make({
      hello: (h) => this.onHello(h),
      note: (n) => this.onNote(n),
      change: () => this.onChange(),
      closed: () => this.authLost(),
      refused: (e) => {
        if (e.data?.nozzle_on_bed) this.onBed.refused(e.message);
      },
    });
    this.store = new ObjectStore(
      (m, p) => this.client.call(m, p),
      () => this.onObjects(),
    );
    this.store.want('shell', SHELL_WANT);
    this.client.subscribe(['event', 'console']);
  }

  /** Open the connection (again after `stop`). */
  start(): void {
    if (this.started) return;
    this.started = true;
    this.everOpen = false;
    this.client.start();
  }

  /** Follow the login: connected unless a login is known to be needed
   *  (also while `/api/auth` gives no answer: the socket may well work,
   *  and the stop must not depend on that request). */
  followAuth(needed: boolean): void {
    if (needed) this.stop();
    else this.start();
  }

  /** Close the connection (a log out): the link becomes `closed`, and
   *  nothing of the printer's state is shown until `start`. A failure of
   *  the closed session is forgotten, except the emergency stop's (it
   *  stays until dismissed or until a later stop is sent). */
  stop(): void {
    if (!this.started) return;
    this.started = false;
    this.client.stop();
    this.store.disconnect();
    this.failures = this.failures.filter((f) => f.method === 'estop');
    this.onChange();
  }

  /** Attach a part of the page: `want` joins the subscription, `port`
   *  hears the connection. Called with an open connection, the port gets
   *  its hello, a change and the objects at once. Returns the detach. */
  attach(port: Port, want?: Want, onerror: ((e: unknown) => void) | null = currentFault()): () => void {
    const owner = `p${++this.owners}`;
    if (want) this.store.want(owner, want);
    this.ports.set(port, onerror);
    const hello = this.link === 'open' ? this.client.hello : null;
    if (hello) this.guard(port, (p) => p.hello?.(hello));
    this.guard(port, (p) => p.change?.());
    this.guard(port, (p) => p.objects?.());
    return () => {
      this.ports.delete(port);
      if (want) this.store.drop(owner);
    };
  }

  /** Tell every attached part (`f` per port), each on its own. */
  private tell(f: (p: Port) => void): void {
    for (const p of [...this.ports.keys()]) this.guard(p, f);
  }

  private guard(p: Port, f: (p: Port) => void): void {
    try {
      f(p);
    } catch (e) {
      console.error('a part of the page failed on a connection event:', e);
      try {
        this.ports.get(p)?.(e);
      } catch {
        // The report itself failed: logged above.
      }
    }
  }

  /** The values shown in the top bar are current. */
  get live(): boolean {
    return this.link === 'open' && this.snapped && this.storeError === null;
  }

  /** Every want's values are current (a panel's "values not live" is
   *  this one: just after it attached, its objects are on their way). */
  get panelsLive(): boolean {
    return this.link === 'open' && this.storeLive;
  }

  /** Why the panels' values are not current (null when they are). */
  get staleWhy(): string | null {
    if (this.panelsLive) return null;
    if (this.link !== 'open') return 'reconnecting to the daemon';
    if (this.storeError) return this.storeError;
    return 'waiting for the current values';
  }

  /** The daemon's summary while the values are live (null otherwise). */
  get summary(): Summary | null {
    return this.live ? (this.objs.get<DaemonObj>('daemon')?.summary ?? null) : null;
  }

  /** The job as the pages show it (null: no job). */
  get job(): JobStatus | null {
    return jobStatus(this.objs.get<JobObj>('job'));
  }

  private onChange(): void {
    this.link = this.client.link;
    this.attempt = this.client.attempt;
    if (this.link === 'open') {
      this.everOpen = true;
      // The printer API answers: it outranks the feed for good (never a
      // recording while, or after, the link is open).
      feedStatusFor(this).apiAnswered();
    }
    if (this.link !== 'open') {
      this.store.disconnect();
      this.snapped = false;
    }
    this.tell((p) => p.change?.());
  }

  private onHello(h: Hello): void {
    // A new connection: the daemon replays its event log; a new instance
    // (a restarted daemon) also has a new console.
    if (this.hello && this.hello.instance !== h.instance) {
      this.console = [];
      this.machineDown = true;
    }
    this.events = [];
    this.onBed.hello(h.instance);
    this.hello = h;
    this.problem = apiProblem(h);
    this.snapped = false;
    this.helloView = this.store.view;
    this.store.connect();
    this.tell((p) => p.hello?.(h));
  }

  private onNote(n: Notification): void {
    switch (n.topic) {
      case 'objects':
        this.store.onDelta(n.data);
        break;
      case 'event':
        if (!this.events.some((e) => e.seq === n.data.seq)) {
          this.events = [...this.events, n.data].slice(-KEPT);
          this.onBed.event(n.data);
          this.tell((p) => p.event?.(n.data));
        }
        break;
      case 'console':
        this.onBed.console(n.data);
        this.addConsole(n.data);
        break;
    }
    this.tell((p) => p.note?.(n));
  }

  private onObjects(): void {
    this.storeLive = this.store.live && this.store.error === null;
    this.storeError = this.store.error;
    // A snapshot taken on this connection (not the look held from before).
    if (this.storeLive && this.store.view !== this.helloView && this.store.view.snapshot) this.snapped = true;
    if (this.store.view !== this.objs) this.objs = this.store.view;
    this.machineUp();
    this.tell((p) => p.objects?.());
  }

  /** The machine is up after a fault, reload, reconnect (by any
   *  client) or daemon restart: the failures kept are of the machine before it, so they go.
   *  The emergency stop's stays until dismissed. */
  private machineUp(): void {
    const s = this.summary;
    if (s === null) return;
    const up = s === 'idle' || s === 'printing' || s === 'paused';
    if (up && this.machineDown) this.failures = this.failures.filter((f) => f.method === 'estop');
    this.machineDown = !up;
  }

  /** Send `method` once; a refusal lands in `failure` (and resolves to
   *  null). Never re-sent. */
  async run<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result'] | null> {
    this.clearFailure(method);
    this.busy = [...this.busy, method];
    const answered = method === 'gcode.run' ? this.line((params as { line: string }).line) : () => {};
    try {
      return await this.client.call(method, params);
    } catch (e) {
      this.keep(failure(method, e));
      return null;
    } finally {
      answered();
      const i = this.busy.indexOf(method);
      this.busy = this.busy.filter((_, k) => k !== i);
    }
  }

  /** Lift Z 2 mm off the bed, upwards only; done, the nozzle no longer
   *  counts as resting on it. */
  async lift(): Promise<void> {
    if (await this.run('machine.force_move', { z: 2 })) this.onBed.lifted();
  }

  /** Note a G-code line as sent; the returned call notes its answer. */
  private line(text: string): () => void {
    this.lines = [...this.lines, text];
    return () => {
      const i = this.lines.indexOf(text);
      this.lines = this.lines.filter((_, k) => k !== i);
    };
  }

  /** Show a refusal of this page's own (bad input; nothing was sent). */
  refuse(method: string, message: string, kind: Failure['kind'] = 'unsent'): void {
    this.keep({ kind, method, message });
  }

  /** The newest failure kept (null: none). */
  get failure(): Failure | null {
    return this.failures.at(-1) ?? null;
  }

  /** Forget the failure of `method` (a new request of it supersedes it). */
  clearFailure(method: string): void {
    if (this.failures.some((f) => f.method === method)) this.failures = this.failures.filter((f) => f.method !== method);
  }

  /** The user dismissed `f`. */
  dismiss(f: Failure): void {
    this.failures = this.failures.filter((x) => x !== f);
  }

  private keep(f: Failure): void {
    const all = [...this.failures.filter((x) => x.method !== f.method), f];
    // The emergency stop's failure is never pushed out by others.
    const others = all.filter((x) => x.method !== 'estop');
    const drop = others.slice(0, Math.max(0, all.length - KEPT_FAILURES));
    this.failures = all.filter((x) => !drop.includes(x));
  }

  /** The emergency stop: one request per click, no confirmation, also
   *  while another one is in flight (each click is its own request). */
  estop(): Promise<unknown> {
    // Sent first; then the parts of the page hear of it.
    const answer = this.run('estop', {});
    this.tell((p) => p.estop?.());
    return answer;
  }

  isBusy(method: Method): boolean {
    return this.busy.includes(method);
  }

  /** One console line. Its outcome arrives on the `console` topic like
   *  everybody else's; a line refused before it ran is shown here. */
  async send(line: string): Promise<void> {
    const text = line.trim();
    if (!text) return;
    this.sent.push(text);
    const answered = this.line(text);
    try {
      await this.client.call('gcode.run', { line: text });
    } catch (e) {
      // `refused` and `fault` ran (and are on the console topic); anything
      // else never reached the machine.
      const ran = e instanceof ApiFailure && (e.code === 'refused' || e.code === 'fault');
      if (!ran) {
        this.forget(text);
        // Never ran, so no daemon time: it takes the newest time seen (an
        // event's or a row's), so that the log merged by time keeps it
        // after what came before it and before what comes later.
        this.pushConsole({ key: `l${this.local++}`, seq: null, t_s: this.newestTime(), line: text, output: [], error: describe(e), mine: true, truncated: false });
      }
    } finally {
      answered();
    }
  }

  /** The newest daemon time of a console row or an event (null: none). */
  private newestTime(): number | null {
    let t: number | null = null;
    for (const r of this.console) if (r.t_s != null && (t === null || r.t_s > t)) t = r.t_s;
    const e = this.events.at(-1);
    if (e && (t === null || e.t_s > t)) t = e.t_s;
    return t;
  }

  private addConsole(e: ConsoleEntry): void {
    const key = `s${e.seq}`;
    if (this.console.some((r) => r.key === key)) return;
    const mine = this.forget(e.line);
    this.pushConsole({
      key,
      seq: e.seq,
      t_s: e.t_s,
      line: e.line,
      output: e.output,
      error: e.error ? `${e.error.code}: ${e.error.message}` : null,
      mine,
      truncated: e.truncated,
    });
  }

  /** Add a console row in `seq` order. A row without a `seq` (a line
   *  refused before it ran, shown locally) is placed just after the highest
   *  daemon sequence seen so far (a fractional `seq`), so it stays the
   *  newest until the next live entry arrives instead of pinning to the
   *  bottom. This keeps the log in order even when a replayed entry arrives
   *  after a live one of the same stretch (the daemon may deliver either
   *  first). */
  private pushConsole(row: ConsoleRow): void {
    const rows = [...this.console];
    if (row.seq === null) {
      const high = rows.reduce((m, r) => (r.seq != null && Number.isInteger(r.seq) && r.seq > m ? r.seq : m), 0);
      row.seq = high + 0.5;
    }
    const i = rows.findIndex((r) => (r.seq ?? Infinity) > (row.seq ?? Infinity));
    if (i < 0) rows.push(row);
    else rows.splice(i, 0, row);
    this.console = rows.slice(-KEPT);
  }

  private forget(line: string): boolean {
    const i = this.sent.indexOf(line);
    if (i < 0) return false;
    this.sent.splice(i, 1);
    return true;
  }
}

export function describe(e: unknown): string {
  if (e instanceof ApiFailure) return `${e.code}: ${e.message}`;
  return e instanceof Error ? e.message : String(e);
}

function failure(method: Method, e: unknown): Failure {
  if (e instanceof ApiFailure) {
    if (e.delivery === 'lost') return { kind: 'unanswered', method, message: e.message };
    if (e.delivery === 'unsent') return { kind: 'unsent', method, message: e.message };
    return { kind: 'refused', method, message: `${e.code}: ${e.message}` };
  }
  return { kind: 'refused', method, message: e instanceof Error ? e.message : String(e) };
}

const KEY = Symbol('kiseki.app');
const FAULT = Symbol('kiseki.fault');

/** A panel's frame: where an error of a part attached while the panel
 *  mounts goes (`attach` picks it up from the context). */
export function provideFault(f: (e: unknown) => void): void {
  setContext(FAULT, f);
}

/** The fault sink of the component being set up, if any (none outside a
 *  component's setup, or outside a panel). */
function currentFault(): ((e: unknown) => void) | null {
  try {
    return getContext<((e: unknown) => void) | undefined>(FAULT) ?? null;
  } catch {
    return null;
  }
}

/** Give the components below the app's connection (`App.svelte`). */
export function provideApp(app: App): void {
  setContext(KEY, app);
}

/** The app's connection (from `provideApp`). */
export function useApp(): App {
  const a = getContext<App | undefined>(KEY);
  if (!a) throw new Error('no App in context');
  return a;
}

/** The context entry for `mount(..., { context })` in tests. */
export function appContext(app: App): [symbol, App][] {
  return [[KEY, app]];
}
