// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The page's copy of the daemon's object model
// (docs/proposals/api-object-model-proposal.md sections 3 and 4): one
// `objects.subscribe` per connection, its full values, then the deltas of
// topic `objects`.
//
// Several parts of a page say what they need (`want`); the store merges
// their wants into the one selection the connection has and subscribes
// again when that changes. A want names ids, or `collection.*` for every
// member of a collection: the store lists the objects (`objects.list`,
// which also gives the daemon's order) and expands it. A new generation
// (a config reload that changed the set of objects) lists and subscribes
// again; so does a new connection (there is no resume).
import { backoff } from '../socket';
import type { JobObj, JobStatus, Method, Methods, ObjectsDelta, ObjectsGetResult, ObjectsListResult, ObjectValue, Selection } from './types';

/** What a part of a page follows: by id (or `collection.*`), every field
 *  (`null`) or these field paths. `*` alone is every object. */
export type Want = Record<string, string[] | null>;

/** The request function of an [`ApiClient`] (a fake in tests). */
export type Call = <M extends Method>(method: M, params: Methods[M]['params']) => Promise<Methods[M]['result']>;

/** One immutable look at the objects held: replaced whole on every
 *  change, so a page can keep it in `$state.raw`. */
export class Objects {
  constructor(
    /** The model's generation (null before the first snapshot). */
    readonly generation: number | null,
    /** The sequence number of the last snapshot or delta applied. */
    readonly seq: number,
    private readonly values: ReadonlyMap<string, ObjectValue>,
    /** The ids held, in the daemon's order. */
    readonly ids: readonly string[],
    /** Whether this look came from a snapshot (a subscribe answer), not a
     *  delta: a value already there when the page subscribed. */
    readonly snapshot: boolean = false,
  ) {}

  /** The object `id` (its selected fields), or null. */
  get<T>(id: string): T | null {
    return (this.values.get(id) as T | undefined) ?? null;
  }

  has(id: string): boolean {
    return this.values.has(id);
  }

  /** The members of `collection` (`heaters`) in the daemon's order. */
  members<T>(collection: string): { name: string; value: T }[] {
    const p = collection + '.';
    return this.ids.filter((id) => id.startsWith(p)).map((id) => ({ name: id.slice(p.length), value: this.values.get(id) as T }));
  }
}

export const NO_OBJECTS = new Objects(null, 0, new Map(), []);

/** Consecutive refused/failed lists or subscribes before giving up (the
 *  error stays visible; a want change or reconnect tries again). */
const MAX_RETRIES = 5;

function plain(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

/** Apply a delta value to an old one without changing either: objects
 *  member by member, anything else (arrays, leaves, `null`) replaced. */
export function mergeValue(old: unknown, d: unknown): unknown {
  if (!plain(old) || !plain(d)) return d;
  const out: Record<string, unknown> = { ...old };
  for (const [k, v] of Object.entries(d)) out[k] = k in old ? mergeValue(old[k], v) : v;
  return out;
}

/** The merged wants as a selection against an object list: `collection.*`
 *  expanded, ids the list does not have left out, field lists joined
 *  (every field wins). */
export function selection(wants: Iterable<Want>, list: ObjectsListResult): Selection {
  const ids = list.objects.map((o) => o.id);
  const out: Selection = {};
  const add = (id: string, f: string[] | null) => {
    if (!(id in out)) out[id] = f === null ? null : [...f];
    else if (out[id] === null || f === null) out[id] = null;
    else for (const x of f) if (!out[id].includes(x)) out[id].push(x);
  };
  for (const w of wants) {
    for (const [key, f] of Object.entries(w)) {
      if (key === '*') return { '*': null };
      if (key.endsWith('.*')) {
        const p = key.slice(0, -1);
        for (const id of ids) if (id.startsWith(p)) add(id, f);
      } else if (ids.includes(key)) add(key, f);
    }
  }
  return out;
}

/** The job's object as the `JobStatus` the pages show (null: no job). */
export function jobStatus(j: JobObj | null): JobStatus | null {
  if (!j || j.state === 'none') return null;
  return {
    name: j.name ?? '',
    state: j.state,
    id: j.id,
    reason: j.reason,
    line: j.line ?? 0,
    read_line: j.read_line ?? 0,
    total_lines: j.total_lines,
    bytes: j.bytes ?? 0,
    total_bytes: j.total_bytes,
    layer: j.layer,
    progress: j.progress,
    z_mm: j.z_mm,
    elapsed_s: j.elapsed_s ?? 0,
    paused_s: j.paused_s ?? 0,
    remaining_s: j.remaining_s,
    waiting: j.waiting,
    current_object: j.current_object,
    excluded_objects: j.excluded_objects ?? [],
    object_count: j.object_count ?? 0,
  };
}

export class ObjectStore {
  /** The objects now (replaced on every change). */
  view: Objects = NO_OBJECTS;
  /** The snapshot of the selection in force has arrived; deltas apply. */
  live = false;
  /** The last refusal of a list or subscribe (null once one works). */
  error: string | null = null;
  private wants = new Map<string, Want>();
  private list: ObjectsListResult | null = null;
  private values = new Map<string, ObjectValue>();
  private order: string[] = [];
  private generation: number | null = null;
  private seq = 0;
  /** The selection subscribed (JSON), null when none. */
  private subscribed: string | null = null;
  private connected = false;
  /** Counts every sync started; an older one's answers are dropped. */
  private token = 0;
  /** Consecutive failed list/subscribe attempts (a refusal is retried). */
  private retries = 0;
  /** The pending retry, when one is scheduled. */
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(
    private call: Call,
    /** Called after every change of `view`, `live` or `error`. */
    private changed: () => void = () => {},
  ) {}

  /** Follow `want` for `owner` (replaces that owner's want). */
  want(owner: string, want: Want): void {
    this.wants.set(owner, want);
    void this.sync(false);
  }

  /** `owner` follows nothing any more. */
  drop(owner: string): void {
    if (this.wants.delete(owner)) void this.sync(false);
  }

  /** A (new) connection said hello: list and subscribe again. The values
   *  held stay on show until the new snapshot replaces them. */
  connect(): void {
    this.connected = true;
    this.subscribed = null;
    this.retries = 0;
    // An old connection's refusal says nothing about this one.
    this.error = null;
    this.changed();
    void this.sync(true);
  }

  /** The connection is gone: nothing in flight counts any more. */
  disconnect(): void {
    if (!this.connected) return;
    this.connected = false;
    this.token++;
    this.subscribed = null;
    this.clearRetry();
    this.retries = 0;
    this.set({ live: false });
  }

  /** A notification of topic `objects`. */
  onDelta(d: ObjectsDelta): void {
    // Before the snapshot (it supersedes them), or not newer than it.
    if (!this.live || d.seq <= this.seq) return;
    const values = new Map(this.values);
    let order = this.order;
    for (const id of d.removed) {
      values.delete(id);
      order = order.filter((x) => x !== id);
    }
    for (const [id, v] of Object.entries(d.changed)) {
      const old = values.get(id);
      // An id that is neither added nor held comes from a selection this
      // store no longer holds (a dropped want, a leaked answer): never
      // apply it as a bare partial object.
      if (!d.added.includes(id) && old === undefined) continue;
      values.set(id, d.added.includes(id) || old === undefined ? v : (mergeValue(old, v) as ObjectValue));
      if (!order.includes(id)) order = [...order, id];
    }
    const regen = this.generation !== null && d.generation !== this.generation;
    this.values = values;
    this.order = order;
    this.seq = d.seq;
    this.generation = d.generation;
    this.publish();
    // Another set of objects: `collection.*` may name other ids now.
    if (regen) void this.sync(true);
  }

  private async sync(relist: boolean): Promise<void> {
    if (!this.connected) return;
    this.clearRetry();
    const t = ++this.token;
    try {
      if (relist || !this.list) {
        const l = await this.call('objects.list', {});
        if (t !== this.token) return;
        this.list = l;
      }
      const sel = selection(this.wants.values(), this.list);
      const key = JSON.stringify(sel);
      if (key === this.subscribed && this.live && !relist) return;
      if (Object.keys(sel).length === 0) {
        if (this.subscribed !== null) await this.call('objects.unsubscribe', {});
        if (t !== this.token) return;
        this.subscribed = null;
        this.snapshot({ seq: this.seq, generation: this.list.generation, objects: {} });
        return;
      }
      // Deltas of the old selection that arrive before the answer are
      // dropped: the answer's full values replace them. Mark the selection
      // before the await, so a drop while it is in flight still unsubscribes.
      this.subscribed = key;
      this.set({ live: false });
      const r = await this.call('objects.subscribe', { select: sel });
      if (t !== this.token) return;
      this.snapshot(r);
    } catch (e) {
      if (t !== this.token) return;
      // A refused or failed list or subscribe while the connection is up:
      // the set of objects may have changed between the list and the
      // subscribe, so list again after a bounded backoff. The error stays
      // visible, and `live` false, until one works.
      this.set({ error: e instanceof Error ? e.message : String(e), live: false });
      if (this.retries < MAX_RETRIES) {
        this.retries += 1;
        this.timer = setTimeout(() => {
          this.timer = null;
          void this.sync(true);
        }, backoff(this.retries - 1));
      }
    }
  }

  private snapshot(r: ObjectsGetResult): void {
    const values = new Map(Object.entries(r.objects));
    const listed = (this.list?.objects ?? []).map((o) => o.id).filter((id) => values.has(id));
    this.order = [...listed, ...[...values.keys()].filter((id) => !listed.includes(id))];
    this.values = values;
    this.seq = r.seq;
    this.generation = r.generation;
    this.live = true;
    this.error = null;
    this.retries = 0;
    this.publish(true);
    // The list and this answer were taken in different generations (a
    // reload between them): `collection.*` may name other ids now.
    if (r.generation !== this.list?.generation) void this.sync(true);
  }

  private clearRetry(): void {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
  }

  private set(p: { live?: boolean; error?: string }): void {
    if (p.live !== undefined) this.live = p.live;
    if (p.error !== undefined) this.error = p.error;
    this.changed();
  }

  private publish(snapshot = false): void {
    this.view = new Objects(this.generation, this.seq, this.values, this.order, snapshot);
    this.changed();
  }
}
