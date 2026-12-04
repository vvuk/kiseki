// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// State of the control page: the daemon's state document, the shared
// console, the event log and the job, fed by the API client.
import { ApiClient, ApiFailure, apiProblem, type Handlers, type Link } from '../api/client';
import { FILES_PATH, MAX_UPLOAD } from '../api/types';
import type { ApiError, ConsoleEntry, Event, FileInfo, GcodeOffsetState, Hello, Method, Methods, Notification, StateDoc, UploadResult } from '../api/types';

/** What an upload sends: `fetch` in the page, a fake in tests. */
export type Put = (url: string, body: Blob) => Promise<{ ok: boolean; status: number; text(): Promise<string> }>;

const put: Put = (url, body) => fetch(url, { method: 'PUT', body });

/** Console lines and events kept on the page. */
export const KEPT = 200;

/** A console row: a line with its outcome, or a refusal that never ran. */
export interface ConsoleRow {
  key: string;
  t_s: number | null;
  line: string;
  output: string[];
  error: string | null;
  /** Sent from this page (other clients' lines are shown too). */
  mine: boolean;
}

export class ControlView {
  client: ApiClient;
  link = $state<Link>('connecting');
  attempt = $state(0);
  hello = $state.raw<Hello | null>(null);
  problem = $state<string | null>(null);
  state = $state.raw<StateDoc | null>(null);
  events = $state.raw<Event[]>([]);
  console = $state.raw<ConsoleRow[]>([]);
  files = $state.raw<FileInfo[]>([]);
  filesDir = $state('');
  /** Methods with a request in flight (their buttons are disabled). */
  busy = $state<string[]>([]);
  /** The last refusal or failure of a button, shown until the next action. */
  failure = $state<string | null>(null);
  /** The file being uploaded, if any. */
  uploading = $state<string | null>(null);
  private local = 0;
  /** Lines this page sent whose console entry has not arrived yet. */
  private sent: string[] = [];

  constructor(
    make: (h: Handlers) => ApiClient = (h) => new ApiClient(h),
    private putFile: Put = put,
  ) {
    this.client = make({
      hello: (h) => this.onHello(h),
      note: (n) => this.onNote(n),
      change: () => this.onChange(),
    });
  }

  start(): void {
    this.client.subscribe(['state', 'event', 'console']);
    this.client.start();
  }

  stop(): void {
    this.client.stop();
  }

  onChange(): void {
    this.link = this.client.link;
    this.attempt = this.client.attempt;
  }

  onHello(h: Hello): void {
    // A new connection: the daemon replays its event log; a new instance
    // (a restarted daemon) also has a new console.
    if (this.hello && this.hello.instance !== h.instance) this.console = [];
    this.hello = h;
    this.problem = apiProblem(h);
    this.events = [];
    void this.loadFiles();
  }

  onNote(n: Notification): void {
    switch (n.topic) {
      case 'state':
        this.state = n.data;
        break;
      case 'event':
        if (!this.events.some((e) => e.seq === n.data.seq)) {
          this.events = [...this.events, n.data].slice(-KEPT);
          // Another client uploaded or deleted a file: list again.
          if (/^file .* (uploaded|deleted)/.test(n.data.message) && this.hello) void this.loadFiles();
        }
        break;
      case 'console':
        this.addConsole(n.data);
        break;
      case 'job':
        break;
    }
  }

  private addConsole(e: ConsoleEntry): void {
    const key = `s${e.seq}`;
    if (this.console.some((r) => r.key === key)) return;
    const mine = this.forget(e.line);
    const row: ConsoleRow = {
      key,
      t_s: e.t_s,
      line: e.line,
      output: e.output,
      error: e.error ? `${e.error.code}: ${e.error.message}` : null,
      mine,
    };
    this.console = [...this.console, row].slice(-KEPT);
  }

  /** Run `method`; a refusal lands in `failure` (and resolves to null). */
  async run<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result'] | null> {
    this.failure = null;
    this.busy = [...this.busy, method];
    try {
      return await this.client.call(method, params);
    } catch (e) {
      this.failure = `${method}: ${describe(e)}`;
      return null;
    } finally {
      const i = this.busy.indexOf(method);
      this.busy = this.busy.filter((_, k) => k !== i);
    }
  }

  /** Live G-code offset: add `mm` to one axis. One request per call,
   * never re-sent (a lost answer is not retried: the state shows the
   * value in force). */
  adjustOffset(axis: 'x' | 'y' | 'z', mm: number): Promise<GcodeOffsetState | null> {
    return this.run('gcode_offset.adjust', { [axis]: mm });
  }

  /** Live G-code offset: set X and Y (mm; a blank field stays). */
  setOffsetXY(x: number | null, y: number | null): Promise<GcodeOffsetState | null> {
    const p: { x?: number; y?: number } = {};
    if (x != null && Number.isFinite(x)) p.x = x;
    if (y != null && Number.isFinite(y)) p.y = y;
    if (p.x === undefined && p.y === undefined) return Promise.resolve(null);
    return this.run('gcode_offset.set', p);
  }

  /** One console line. Its outcome arrives on the `console` topic like
   *  everybody else's; a line refused before it ran is shown here. */
  async send(line: string): Promise<void> {
    const text = line.trim();
    if (!text) return;
    this.failure = null;
    this.sent.push(text);
    try {
      await this.client.call('gcode.run', { line: text });
    } catch (e) {
      // `refused` and `fault` ran (and are on the console topic); anything
      // else never reached the machine.
      const ran = e instanceof ApiFailure && (e.code === 'refused' || e.code === 'fault');
      if (!ran) {
        this.forget(text);
        const row: ConsoleRow = { key: `l${this.local++}`, t_s: null, line: text, output: [], error: describe(e), mine: true };
        this.console = [...this.console, row].slice(-KEPT);
      }
    }
  }

  async loadFiles(): Promise<void> {
    try {
      const f = await this.client.call('files.list', {});
      this.files = f.files;
      this.filesDir = f.dir;
    } catch {
      // Shown as an empty list; the next hello or a click loads again.
    }
  }

  /** Upload `file` as `name` (`PUT /api/files/NAME` on the daemon's
   *  port); the list follows. A refusal lands in `failure`. */
  async upload(file: Blob, name: string): Promise<UploadResult | null> {
    this.failure = null;
    if (file.size > MAX_UPLOAD) {
      this.failure = `upload ${name}: too-large: ${file.size} bytes (at most ${MAX_UPLOAD})`;
      return null;
    }
    this.uploading = name;
    try {
      const r = await this.putFile(FILES_PATH + encodeURIComponent(name), file);
      const text = await r.text();
      if (!r.ok) {
        let why = `HTTP ${r.status}`;
        try {
          const e = JSON.parse(text) as ApiError;
          why = `${e.code}: ${e.message}`;
        } catch {
          // Not an API error body.
        }
        this.failure = `upload ${name}: ${why}`;
        return null;
      }
      const u = JSON.parse(text) as UploadResult;
      await this.loadFiles();
      return u;
    } catch (e) {
      this.failure = `upload ${name}: ${describe(e)}`;
      return null;
    } finally {
      this.uploading = null;
    }
  }

  /** Delete `name` from the daemon's G-code directory; the list follows. */
  async deleteFile(name: string): Promise<boolean> {
    const r = await this.run('files.delete', { name });
    if (r) await this.loadFiles();
    return r !== null;
  }

  /** The running (or queued) job's file: not deletable, not replaceable. */
  get jobFile(): string | null {
    return this.state?.job?.name ?? null;
  }

  private forget(line: string): boolean {
    const i = this.sent.indexOf(line);
    if (i < 0) return false;
    this.sent.splice(i, 1);
    return true;
  }

  isBusy(method: Method): boolean {
    return this.busy.includes(method);
  }
}

function describe(e: unknown): string {
  if (e instanceof ApiFailure) return `${e.code}: ${e.message}`;
  return e instanceof Error ? e.message : String(e);
}
