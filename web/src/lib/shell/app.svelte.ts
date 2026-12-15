// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The app-level connection the shell uses: one `ApiClient` (WebSocket
// `/api/ws`), one object store and a request sender, for the top bar
// (state, heaters, devices, emergency stop) and the banner.
//
// The request rules are the control page's: one request per click, never
// re-sent (a lost answer is not retried), the methods in flight listed in
// `busy`, a refusal or a lost answer kept in `failure` until the next
// request.
//
// What is shown is only ever current: `live` (the link open and the
// snapshot of this connection applied) gates the state, the heaters, the
// devices and the fault banner; before the snapshot, after a refused
// subscribe and after `stop` (a log out: the link is `closed`) the top bar
// shows no printer state (`status.ts` `pill`). Stage 0: the
// control and calibration pages still open their own connection
// (`control/view.svelte.ts`, `calibration/*.svelte.ts`); the split of the
// control view onto this one is stage 1.
import { ApiClient, ApiFailure, apiProblem, type Handlers, type Link } from '../api/client';
import { NO_OBJECTS, ObjectStore, type Objects, type Want } from '../api/objects';
import type { DaemonObj, Hello, Method, Methods, Notification, Summary } from '../api/types';
import { auth } from '../auth.svelte';

/** The objects the shell follows. */
export const SHELL_WANT: Want = {
  daemon: null,
  machine: ['state', 'reason', 'release_in_s', 'fault_released'],
  'heaters.*': ['temp', 'target'],
  'devices.*': ['link_failed'],
  job: ['state', 'name', 'progress', 'remaining_s'],
};

/** A request the shell sent that did not work: `refused` (the daemon
 *  answered with an error), `unanswered` (sent, the connection was lost
 *  before the answer: it may or may not have acted), `unsent` (no
 *  connection to send it on). */
export interface Failure {
  kind: 'refused' | 'unanswered' | 'unsent';
  method: Method;
  message: string;
}

export class App {
  client: ApiClient;
  store: ObjectStore;
  link = $state<Link>('connecting');
  attempt = $state(0);
  hello = $state.raw<Hello | null>(null);
  /** Why this page cannot use the daemon (an API version mismatch). */
  problem = $state<string | null>(null);
  /** The objects followed (replaced on every change). */
  objs = $state.raw<Objects>(NO_OBJECTS);
  /** The store's subscription is live and not refused. */
  storeLive = $state(false);
  /** Why the store has no snapshot on this connection (a refused list or
   *  subscribe), or null. */
  storeError = $state<string | null>(null);
  /** Methods with a request in flight. */
  busy = $state<string[]>([]);
  /** The last refusal or failure of a shell request (shown in the banner
   *  until the next request or until dismissed). */
  failure = $state<Failure | null>(null);
  private started = false;

  constructor(
    make: (h: Handlers) => ApiClient = (h) => new ApiClient(h),
    private authLost: () => void = () => auth.lost(),
  ) {
    this.client = make({
      hello: (h) => this.onHello(h),
      note: (n) => this.onNote(n),
      change: () => this.onChange(),
      closed: () => this.authLost(),
    });
    this.store = new ObjectStore(
      (m, p) => this.client.call(m, p),
      () => this.onObjects(),
    );
    this.store.want('shell', SHELL_WANT);
  }

  /** Open the connection (again after `stop`). */
  start(): void {
    if (this.started) return;
    this.started = true;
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
   *  nothing of the printer's state is shown until `start`. */
  stop(): void {
    if (!this.started) return;
    this.started = false;
    this.client.stop();
    this.store.disconnect();
    this.onChange();
  }

  /** The values shown are current. */
  get live(): boolean {
    return this.link === 'open' && this.storeLive;
  }

  /** The daemon's summary while the values are live (null otherwise). */
  get summary(): Summary | null {
    return this.live ? (this.objs.get<DaemonObj>('daemon')?.summary ?? null) : null;
  }

  private onChange(): void {
    this.link = this.client.link;
    this.attempt = this.client.attempt;
    if (this.link !== 'open') this.store.disconnect();
  }

  private onHello(h: Hello): void {
    this.hello = h;
    this.problem = apiProblem(h);
    this.store.connect();
  }

  private onNote(n: Notification): void {
    if (n.topic === 'objects') this.store.onDelta(n.data);
  }

  private onObjects(): void {
    this.storeLive = this.store.live && this.store.error === null;
    this.storeError = this.store.error;
    if (this.store.view !== this.objs) this.objs = this.store.view;
  }

  /** Send `method` once; a refusal lands in `failure` (and resolves to
   *  null). Never re-sent. */
  async run<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result'] | null> {
    this.failure = null;
    this.busy = [...this.busy, method];
    try {
      return await this.client.call(method, params);
    } catch (e) {
      this.failure = failure(method, e);
      return null;
    } finally {
      const i = this.busy.indexOf(method);
      this.busy = this.busy.filter((_, k) => k !== i);
    }
  }

  /** The emergency stop: one request per click, no confirmation, also
   *  while another one is in flight (each click is its own request). */
  estop(): Promise<unknown> {
    return this.run('estop', {});
  }

  isBusy(method: Method): boolean {
    return this.busy.includes(method);
  }
}

function failure(method: Method, e: unknown): Failure {
  if (e instanceof ApiFailure) {
    if (e.delivery === 'lost') return { kind: 'unanswered', method, message: e.message };
    if (e.delivery === 'unsent') return { kind: 'unsent', method, message: e.message };
    return { kind: 'refused', method, message: `${e.code}: ${e.message}` };
  }
  return { kind: 'refused', method, message: e instanceof Error ? e.message : String(e) };
}
