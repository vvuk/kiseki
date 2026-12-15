// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// State of the control page: the daemon's objects (the object model,
// `../api/objects`), the shared console, the event log and the job, fed by
// the API client.
import { ApiClient, ApiFailure, apiProblem, type Handlers, type Link } from '../api/client';
import { jobStatus, NO_OBJECTS, ObjectStore, type Objects, type Want } from '../api/objects';
import { FILES_PATH, MAX_UPLOAD } from '../api/types';
import { macroLine } from './controls';
import { auth } from '../auth.svelte';
import type { ApiError, ConsoleEntry, Event, FactorsState, FileInfo, GcodeOffsetState, Hello, JobObj, JobObjectsResult, JobStatus, MacroInfo, Method, Methods, Notification, OutputResult, UploadResult } from '../api/types';

/** What an upload sends: `fetch` in the page, a fake in tests. */
export type Put = (url: string, body: Blob) => Promise<{ ok: boolean; status: number; text(): Promise<string> }>;

const put: Put = (url, body) => fetch(url, { method: 'PUT', body });

/** Console lines and events kept on the page. */
export const KEPT = 200;

/** The objects the control page shows. */
export const CONTROL_WANT: Want = {
  daemon: null,
  config: null,
  machine: null,
  toolhead: null,
  'heaters.*': null,
  'fans.*': null,
  job: null,
  last_job: null,
  gcode_offset: null,
  factors: null,
};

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

export class ControlView {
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
  events = $state.raw<Event[]>([]);
  console = $state.raw<ConsoleRow[]>([]);
  files = $state.raw<FileInfo[]>([]);
  filesDir = $state('');
  /** The config's macros (`macros.list`), hidden ones included. */
  macros = $state.raw<MacroInfo[]>([]);
  /** Methods with a request in flight (their buttons are disabled). */
  busy = $state<string[]>([]);
  /** The last refusal or failure of a button, shown until the next action. */
  failure = $state<string | null>(null);
  /** The file being uploaded, if any. */
  uploading = $state<string | null>(null);
  /** The running job's objects (outlines, bed) as `job.objects` last
   *  answered; null with no job or no labels. The excluded set and the
   *  current object come from the `job` object, not from here. */
  objects = $state.raw<JobObjectsResult | null>(null);
  /** The object picked on the plate or in the list, with the job
   *  identifier of the `job.objects` reply it was picked from: the pair
   *  the exclusion request carries, and nothing else. */
  private pick = $state.raw<{ name: string; job: string | null } | null>(null);
  /** The last refusal of an exclusion or of the list read. */
  objectsError = $state<string | null>(null);
  /** A pick dropped because of what happened meanwhile (shown briefly). */
  objectsNotice = $state<string | null>(null);
  /** An exclusion request is in flight. */
  excluding = $state(false);
  /** What the list was last fetched for: job id and object count. */
  private objectsKey: string | null = null;
  private objectsSeq = 0;
  /** The pick of the request in flight. */
  private inflight: object | null = null;
  private local = 0;
  /** Lines this page sent whose console entry has not arrived yet. */
  private sent: string[] = [];

  constructor(
    make: (h: Handlers) => ApiClient = (h) => new ApiClient(h),
    private putFile: Put = put,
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
    this.store.want('control', CONTROL_WANT);
  }

  start(): void {
    this.client.subscribe(['event', 'console']);
    this.client.start();
  }

  stop(): void {
    this.client.stop();
    this.store.disconnect();
  }

  onChange(): void {
    this.link = this.client.link;
    this.attempt = this.client.attempt;
    if (this.link !== 'open') this.store.disconnect();
  }

  /** The job as the pages show it (null: no job). */
  get job(): JobStatus | null {
    return jobStatus(this.objs.get<JobObj>('job'));
  }

  /** The values shown are current: the connection is open and the
   *  store's subscription is live and not refused. */
  get live(): boolean {
    return this.link === 'open' && this.storeLive && this.storeError === null;
  }

  /** Why the values are not current (`null` when they are): reconnecting,
   *  updating after a reload/re-subscribe, or the subscription refused. */
  get staleWhy(): string | null {
    if (this.live) return null;
    if (this.link !== 'open') return 'reconnecting to the daemon';
    if (this.storeError) return this.storeError;
    return 'waiting for the current values';
  }

  private onObjects(): void {
    this.storeLive = this.store.live;
    this.storeError = this.store.error;
    if (this.store.view === this.objs) return;
    this.objs = this.store.view;
    this.followObjects(this.job);
    this.dropExcludedPick(this.job);
  }

  onHello(h: Hello): void {
    // A new connection: the daemon replays its event log; a new instance
    // (a restarted daemon) also has a new console.
    if (this.hello && this.hello.instance !== h.instance) this.console = [];
    this.hello = h;
    this.problem = apiProblem(h);
    this.events = [];
    // The objects that follow say what to fetch again.
    this.objectsKey = null;
    this.store.connect();
    void this.loadFiles();
    void this.loadMacros();
  }

  /** The picked name, only while it belongs to the displayed list: a pick
   *  whose job identifier is not the list's can never be confirmed. */
  get selected(): string | null {
    const p = this.pick;
    return p && this.objects && p.job === this.objects.job ? p.name : null;
  }

  /** The job identifier of the pushed status (null without one). */
  private get stateJob(): string | null {
    return this.job?.id ?? null;
  }

  /** Fetch `job.objects` when a job with labels starts or its job
   *  identifier or object count changes; drop it when there is none. No
   *  timer: the excluded set and the current object follow the state.
   *  A change of job identifier clears the list, the pick and the notices
   *  at once, before the new reply: the old plate is never shown with the
   *  new job's flags. */
  private followObjects(j: JobStatus | null): void {
    const key = j && j.object_count > 0 ? `${j.id ?? ''}|${j.object_count}` : null;
    if (key === this.objectsKey) return;
    const jobChanged = key === null || this.objectsKey === null || key.split('|')[0] !== this.objectsKey.split('|')[0];
    this.objectsKey = key;
    if (jobChanged) {
      this.pick = null;
      this.objects = null;
      this.objectsError = null;
      this.objectsNotice = null;
      this.objectsSeq++;
    }
    if (key === null) {
      this.objectsSeq++;
      this.objects = null;
      return;
    }
    void this.loadObjects();
  }

  /** Another client excluded the picked object: drop the pick. */
  private dropExcludedPick(j: JobStatus | null): void {
    const p = this.pick;
    if (!p || p === this.inflight) return;
    if (j?.excluded_objects.includes(p.name)) {
      this.pick = null;
      this.objectsNotice = `${p.name} was excluded meanwhile: nothing to confirm.`;
    }
  }

  async loadObjects(): Promise<void> {
    const seq = ++this.objectsSeq;
    try {
      const r = await this.client.call('job.objects', {});
      if (seq !== this.objectsSeq) return;
      // A reply for another job than the pushed status's is never shown.
      if (r.job !== this.stateJob) return;
      this.objects = r;
      const p = this.pick;
      if (p && p !== this.inflight) {
        const gone = p.job !== r.job || !r.objects.some((o) => o.name === p.name);
        const out = this.job?.excluded_objects.includes(p.name);
        if (gone || out) {
          this.pick = null;
          this.objectsNotice = `${p.name} is no longer on the plate: nothing to confirm.`;
        }
      }
    } catch (e) {
      if (seq !== this.objectsSeq) return;
      // The job ended between the state and the read: nothing to show.
      this.objects = null;
      this.pick = null;
      this.objectsError = `job.objects: ${describe(e)}`;
    }
  }

  /** Pick `name` (an object of the displayed list that is not excluded)
   *  for the confirm step; null cancels. */
  selectObject(name: string | null): void {
    if (name === null) {
      this.pick = null;
      return;
    }
    const list = this.objects;
    if (!list || list.job !== this.stateJob) return;
    if (!list.objects.some((o) => o.name === name)) return;
    if (this.job?.excluded_objects.includes(name)) return;
    this.objectsNotice = null;
    this.pick = { name, job: list.job };
  }

  /** Exclude the picked object: one request carrying the pick's name and
   *  the job identifier of the list it was picked from; never re-sent. A
   *  refusal is shown and the list is read again. */
  async confirmExclude(): Promise<void> {
    const p = this.pick;
    const list = this.objects;
    if (!p || !list || p.job !== list.job || list.job !== this.stateJob || this.excluding) return;
    this.excluding = true;
    this.inflight = p;
    this.objectsError = null;
    try {
      await this.client.call('job.exclude_object', p.job === null ? { name: p.name } : { name: p.name, job: p.job });
    } catch (e) {
      this.objectsError = `Not excluded: ${describe(e)}`;
    } finally {
      this.excluding = false;
      this.inflight = null;
      // Only this request's pick: a pick made for a later job stays.
      if (this.pick === p) this.pick = null;
    }
    void this.loadObjects();
  }

  onNote(n: Notification): void {
    switch (n.topic) {
      case 'objects':
        this.store.onDelta(n.data);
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
      const high = rows.reduce(
        (m, r) => (r.seq != null && Number.isInteger(r.seq) && r.seq > m ? r.seq : m),
        0,
      );
      row.seq = high + 0.5;
    }
    const i = rows.findIndex((r) => (r.seq ?? Infinity) > (row.seq ?? Infinity));
    if (i < 0) rows.push(row);
    else rows.splice(i, 0, row);
    this.console = rows.slice(-KEPT);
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
   * never re-sent (a lost answer is not retried: the `gcode_offset`
   * object shows the value in force). */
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
        this.pushConsole({ key: `l${this.local++}`, seq: null, t_s: null, line: text, output: [], error: describe(e), mine: true, truncated: false });
      }
    }
  }

  /** Jog one axis by `mm` (machine coordinates; `e`: filament mm). One
   *  request per click, never re-sent; one jog at a time (a click while
   *  one runs sends nothing: fast clicks would queue jogs that keep
   *  running after the user stops). */
  jog(axis: 'x' | 'y' | 'z' | 'e', mm: number): Promise<OutputResult | null> {
    if (this.isBusy('machine.jog')) return Promise.resolve(null);
    return this.run('machine.jog', { [axis]: mm });
  }

  /** Home the given axes (empty: all). */
  home(axes: ('x' | 'y' | 'z')[]): Promise<OutputResult | null> {
    return this.run('machine.home', { axes });
  }

  /** One heater's target, °C (0: off). */
  setTarget(heater: string, target: number): Promise<OutputResult | null> {
    if (!Number.isFinite(target)) {
      this.failure = `heater.set_target: ${heater}: not a number`;
      return Promise.resolve(null);
    }
    return this.run('heater.set_target', { heater, target });
  }

  /** Every heater off. */
  allHeatersOff(): Promise<OutputResult | null> {
    return this.run('heater.off_all', {});
  }

  /** One fan's duty, 0..1. */
  setFan(fan: string, duty: number): Promise<OutputResult | null> {
    return this.run('fan.set', { fan, duty });
  }

  /** Speed and/or flow factor, percent (1..1000). One request per call,
   *  never re-sent; the `factors` object shows the value in force. */
  setFactors(f: { speed?: number; flow?: number }): Promise<FactorsState | null> {
    const p: { speed?: number; flow?: number } = {};
    if (f.speed !== undefined && Number.isFinite(f.speed)) p.speed = f.speed;
    if (f.flow !== undefined && Number.isFinite(f.flow)) p.flow = f.flow;
    if (p.speed === undefined && p.flow === undefined) return Promise.resolve(null);
    return this.run('factors.set', p);
  }

  async loadMacros(): Promise<void> {
    try {
      this.macros = (await this.client.call('macros.list', {})).macros;
    } catch {
      // Shown as no macros; the next hello loads again.
    }
  }

  /** Run macro `m` with the form's `values` as a console line (it shows in
   *  the shared console like a typed line). */
  runMacro(m: MacroInfo, values: Record<string, string>): Promise<void> {
    const r = macroLine(m, values);
    if ('error' in r) {
      this.failure = `${m.name}: ${r.error}`;
      return Promise.resolve();
    }
    return this.send(r.line);
  }

  /** Where the browser downloads file `name` from (the same port; the
   *  login cookie goes with it). */
  downloadUrl(name: string): string {
    return FILES_PATH + encodeURIComponent(name);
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
        // The token was removed or the cookie is gone: the login follows.
        if (r.status === 401) this.authLost();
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
    return this.job?.name ?? null;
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
