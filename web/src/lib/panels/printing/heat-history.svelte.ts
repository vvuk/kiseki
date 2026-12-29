// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Temperatures chart's history. Two sources:
//
// - the page's own record: every second from the moment the page opened,
//   each heater's temperature and target, each sensor's temperature and
//   each fan's duty, read from the app's object store (`start`, from `App.svelte`); a
//   second without live values is a gap;
// - the monitor's history, once, when a chart first asks (`backfill`):
//   the feed's WebSocket opened for its backlog only (its hello names the
//   heaters and fans, then two snapshots per `EVERY_S` seconds for up to two
//   hours), closed at `backlog_end`. With telemetry off (`404`) or the
//   feed unavailable, `telemetry` says why and the chart draws from when
//   the page opened.
//
// Times are wall-clock seconds taken once at the start and advanced by
// the monotonic `performance.now()` (a wall clock stepped back by NTP or
// a resume would break the ascending order the chart needs); the feed's
// `t_s` (the daemon's monotonic clock) is mapped onto it by its newest
// snapshot, which arrives just before `backlog_end`. Under the
// simulator's `--sim-pace` other than 1 the daemon's clock is not wall
// time, and the backlog is drawn stretched or compressed. A backlog
// that does not end within BACKFILL_TIMEOUT_MS is given up (said so).
/* eslint-disable svelte/prefer-svelte-reactivity -- the series are plain
   arrays and maps on purpose (thousands of points); the chart redraws on
   `version`, which moves on every change. */
import { NO_OBJECTS, type Objects, type Want } from '../../api/objects';
import type { FanObj, HeaterObj, SensorObj } from '../../api/types';
import type { App } from '../../shell/app.svelte';
import { MONITOR_WS_PATH, probeFeed, type ProbeFetch } from '../../monitor/feed';
import { fanRunning } from '../../telemetry/fan';
import { parseRecord } from '../../telemetry/parse';
import type { Snapshot } from '../../telemetry/types';

/** What the record reads (the shell already follows the heaters). */
export const HISTORY_WANT: Want = { 'heaters.*': ['temp', 'target'], 'sensors.*': ['temp'], 'fans.*': ['duty'] };
/** One sample per this many seconds. */
export const SAMPLE_S = 1;
/** Kept: two hours. */
export const KEEP_S = 2 * 3600;
/** The backlog's thinning: two snapshots per this many seconds. */
export const EVERY_S = 2;

/** One series: a heater's `temp` or `target`, a sensor's `temp` (°C), a
 *  fan's `duty` (the duty it runs at, 0..100 %). */
export interface Track {
  kind: 'heater' | 'sensor' | 'fan';
  name: string;
  field: 'temp' | 'target' | 'duty';
}
export const trackKey = (t: Track) => `${t.kind}:${t.name}:${t.field}`;

/** A series' name for people: a fan says so, unless its name does. */
export const trackLabel = (t: Pick<Track, 'kind' | 'name'>) => (t.kind === 'fan' && !/fan/i.test(t.name) ? `${t.name} fan` : t.name);

/** Where the history before this page comes from. */
export type Telemetry = { state: 'unasked' } | { state: 'loading' } | { state: 'done'; from: number | null } | { state: 'off'; why: string };

/** What the backfill needs of a WebSocket (tests pass a fake). */
export interface FeedSocket {
  onmessage: ((e: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
  onerror: (() => void) | null;
  close(): void;
}

export function feedUrl(loc: { protocol: string; host: string } = location): string {
  return `${loc.protocol === 'https:' ? 'wss://' : 'ws://'}${loc.host}${MONITOR_WS_PATH}?full_s=0&every_s=${EVERY_S}&cap=${Math.ceil((KEEP_S / EVERY_S) * 2)}`;
}

/** The monitor's backlog is given up after this long, ms. */
export const BACKFILL_TIMEOUT_MS = 15_000;

/** Wall-clock seconds that never go back: the wall clock read once, then
 *  advanced by the monotonic clock. */
export function monotonicWallS(): () => number {
  const wall0 = Date.now();
  const mono0 = performance.now();
  return () => (wall0 + (performance.now() - mono0)) / 1000;
}

export class HeatHistory {
  /** Sample times, wall-clock seconds, ascending. */
  t: number[] = [];
  /** By `trackKey`, one value per time (null: none). */
  cols = new Map<string, (number | null)[]>();
  /** Every track seen, in first-seen order. */
  tracks = $state.raw<Track[]>([]);
  /** Moves on every change (the chart redraws). */
  version = $state(0);
  /** When the page's own record began (wall seconds; null: not yet). */
  since = $state<number | null>(null);
  telemetry = $state.raw<Telemetry>({ state: 'unasked' });

  private timer: ReturnType<typeof setInterval> | undefined;
  private detach: (() => void) | null = null;
  private app: App | null = null;

  constructor(
    private openSocket: (url: string) => FeedSocket = (u) => new WebSocket(u) as unknown as FeedSocket,
    private probe: (f?: ProbeFetch) => ReturnType<typeof probeFeed> = probeFeed,
    private nowS: () => number = monotonicWallS(),
  ) {}

  /** Record from now on (once per page). */
  start(app: App): void {
    if (this.timer) return;
    this.app = app;
    this.detach = app.attach({}, HISTORY_WANT, null);
    this.since = this.nowS();
    this.timer = setInterval(() => this.sample(), SAMPLE_S * 1000);
  }

  stop(): void {
    clearInterval(this.timer);
    this.timer = undefined;
    this.detach?.();
    this.detach = null;
  }

  /** One sample of the app's objects (live values only). */
  sample(objs: Objects | null = this.app ? (this.app.storeLive ? this.app.objs.narrow(HISTORY_WANT) : NO_OBJECTS) : null): void {
    if (!objs) return;
    const v = new Map<string, number | null>();
    for (const { name, value } of objs.members<HeaterObj>('heaters')) {
      v.set(trackKey({ kind: 'heater', name, field: 'temp' }), value.temp);
      v.set(trackKey({ kind: 'heater', name, field: 'target' }), value.target);
      this.see({ kind: 'heater', name, field: 'temp' });
      this.see({ kind: 'heater', name, field: 'target' });
    }
    for (const { name, value } of objs.members<SensorObj>('sensors')) {
      v.set(trackKey({ kind: 'sensor', name, field: 'temp' }), value.temp);
      this.see({ kind: 'sensor', name, field: 'temp' });
    }
    for (const { name, value } of objs.members<FanObj>('fans')) {
      v.set(trackKey({ kind: 'fan', name, field: 'duty' }), value.duty == null ? null : value.duty * 100);
      this.see({ kind: 'fan', name, field: 'duty' });
    }
    this.push(this.nowS(), v);
    this.trim();
    this.version++;
  }

  private see(t: Track): void {
    const k = trackKey(t);
    if (this.cols.has(k)) return;
    this.cols.set(k, new Array<number | null>(this.t.length).fill(null));
    this.tracks = [...this.tracks, t];
  }

  private push(at: number, v: Map<string, number | null>): void {
    this.t.push(at);
    for (const [k, c] of this.cols) c.push(v.get(k) ?? null);
  }

  private trim(): void {
    const cut = this.nowS() - KEEP_S;
    let n = 0;
    while (n < this.t.length && this.t[n] < cut) n++;
    if (!n) return;
    this.t.splice(0, n);
    for (const c of this.cols.values()) c.splice(0, n);
  }

  /** Read the monitor's history once (later calls do nothing). */
  backfill(): void {
    if (this.telemetry.state !== 'unasked') return;
    this.telemetry = { state: 'loading' };
    let names: string[] = [];
    let fans: string[] = [];
    const snaps: Snapshot[] = [];
    let done = false;
    let ws: FeedSocket | undefined;
    const fail = async (why = 'The monitor feed closed before its history arrived.') => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      const p = await this.probe().catch(() => null);
      this.telemetry = { state: 'off', why: p?.message ?? why };
    };
    const timer = setTimeout(() => {
      void fail(`The monitor's history did not arrive within ${BACKFILL_TIMEOUT_MS / 1000} s.`);
      ws?.close();
    }, BACKFILL_TIMEOUT_MS);
    try {
      ws = this.openSocket(feedUrl());
    } catch (e) {
      done = true;
      clearTimeout(timer);
      this.telemetry = { state: 'off', why: e instanceof Error ? e.message : String(e) };
      return;
    }
    const sock = ws;
    sock.onmessage = (e) => {
      if (done || typeof e.data !== 'string') return;
      const r = parseRecord(e.data);
      if (!r) return;
      if (r.type === 'hello') {
        names = r.heaters;
        fans = r.fans ?? [];
      }
      else if (r.type === 'snap') snaps.push(r);
      else if (r.type === 'backlog_end') {
        done = true;
        clearTimeout(timer);
        sock.close();
        this.merge(names, snaps, fans);
      }
    };
    sock.onclose = () => void fail();
    sock.onerror = () => void fail();
  }

  /** Put the feed's snapshots older than the page's first sample in
   *  front of the record. */
  merge(names: string[], snaps: Snapshot[], fans: string[] = []): void {
    const newest = snaps.at(-1);
    if (!newest || (!names.length && !fans.length)) {
      this.telemetry = { state: 'done', from: null };
      return;
    }
    const shift = this.nowS() - newest.t_s;
    const first = this.t[0] ?? Infinity;
    const older = snaps.filter((s) => s.t_s + shift < first).sort((a, b) => a.t_s - b.t_s);
    for (const n of names) {
      this.see({ kind: 'heater', name: n, field: 'temp' });
      this.see({ kind: 'heater', name: n, field: 'target' });
    }
    for (const n of fans) this.see({ kind: 'fan', name: n, field: 'duty' });
    const t = older.map((s) => s.t_s + shift);
    const add = new Map<string, (number | null)[]>();
    for (const k of this.cols.keys()) add.set(k, new Array<number | null>(t.length).fill(null));
    older.forEach((s, i) => {
      names.forEach((n, j) => {
        const h = s.heaters[j];
        if (!h) return;
        add.get(trackKey({ kind: 'heater', name: n, field: 'temp' }))![i] = h.temp_c;
        add.get(trackKey({ kind: 'heater', name: n, field: 'target' }))![i] = h.target_c;
      });
      fans.forEach((n, j) => {
        const f = s.fans?.[j];
        if (f) add.get(trackKey({ kind: 'fan', name: n, field: 'duty' }))![i] = fanRunning(f) * 100;
      });
    });
    this.t = [...t, ...this.t];
    for (const [k, c] of this.cols) this.cols.set(k, [...add.get(k)!, ...c]);
    this.trim();
    this.telemetry = { state: 'done', from: this.t[0] ?? null };
    this.version++;
  }
}

/** The page's one record (started by `App.svelte`). */
export const heatHistory = new HeatHistory();
