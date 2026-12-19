// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The monitor's data layer: snapshots turned into columns (one array per
// plotted quantity, aligned with `t`), events, and the stream sequencing
// (hello, backlog, `backlog_end`, live; dedupe by `seq`).
import { formatProblem } from '../telemetry/parse';
import type { Event, Hello, LoadCellMark, LoadCellRec, MonitorStatus, Record, Snapshot } from '../telemetry/types';
import { lowerBound } from './decimate';

export type Num = number | null;

/** Samples kept; above it the oldest half is thinned: every four samples
 *  become two (the first time with each series' minimum, the last time
 *  with each maximum), so "all" keeps reaching back while memory stays
 *  bounded and no dip or spike is lost. 36000 is 30 minutes at 20 Hz. */
export const MAX_POINTS = 36000;
/** Events kept. */
export const MAX_EVENTS = 1000;
/** Load-cell readings kept, all cells together (10 min of one cell at
 *  80 a second); above it the oldest quarter is dropped (raw readings are
 *  never thinned). */
export const MAX_LC_POINTS = 48000;
/** Load-cell marks (tares, triggers, ends) kept. */
export const MAX_LC_MARKS = 1000;
/** Averaging window for rates, s (the stream's 50 ms rates are bursty). */
export const RATE_WINDOW_S = 1;

const num = (v: unknown): Num => (typeof v === 'number' && Number.isFinite(v) ? v : null);

/** Column ids. */
export const col = {
  speed: 'speed',
  ahead: 'ahead',
  segps: 'segps',
  merged: 'merged',
  x: 'x',
  y: 'y',
  z: 'z',
  hold: 'hold',
  holdMax: 'hold_max',
  segs: 'segs',
  ext: 'ext',
  dev: (d: number, k: string) => `d${d}.${k}`,
  motor: (d: number, m: number, k: string) => `d${d}.m${m}.${k}`,
  heater: (h: number, k: string) => `h${h}.${k}`,
  fan: (f: number) => `f${f}.duty`,
  /** a load cell's raw counts, and its counts from the approach's tare */
  lc: (c: string, k: 'raw' | 'force') => `lc.${c}.${k}`,
};

/** Columns on a time base of their own (the load-cell readings: 80 a
 *  second, not one per snapshot). */
export interface Series {
  t: number[];
  cols: Map<string, Num[]>;
}

/** A load-cell mark with its cell. */
export interface CellMark extends LoadCellMark {
  cell: string;
}

export type Phase = 'waiting' | 'backlog' | 'live';

/** Columns thinned by picking real samples, never min/max (positions: a
 *  minimum X with a minimum Y is a point the toolhead never visited). */
const PICKED = new Set<string>([col.x, col.y, col.z, col.ext]);

export class Store {
  hello: Hello | null = null;
  helloKey = '';
  /** A hello whose format this page does not know: nothing is shown. */
  problem: string | null = null;
  phase: Phase = 'waiting';
  monitor: MonitorStatus | null = null;
  /** Hears every `monitor` record (the hub keeps the last for the shell:
   *  a recording or a live daemon). */
  onMonitor: ((m: MonitorStatus) => void) | null = null;
  t: number[] = [];
  seq: number[] = [];
  cols = new Map<string, Num[]>();
  events: Event[] = [];
  last: Snapshot | null = null;
  /** Live snapshots missing from the sequence (the backlog and
   *  `/history` are thinned on purpose and not counted): lost between the
   *  monitor and this page. The tap's own losses are `monitor.dropped`. */
  dropped = 0;
  /** The monitor's stream session this page holds. */
  session: number | null = null;
  /** Bumped on every change; views redraw when it moves. */
  version = 0;
  /** Bumped when the stream is cleared (a new hello). */
  epoch = 0;
  private rolling = new Map<string, { t: number; v: Num }[]>();
  /** Load-cell readings, every cell on one time base. */
  lc: Series = { t: [], cols: new Map() };
  /** Tares, triggers and ends, oldest first. */
  lcMarks: CellMark[] = [];
  /** Load-cell readings lost (by the device, the host or the tap). */
  lcLost = 0;
  /** Load-cell marks lost (by the tap, with the readings they covered). */
  lcMarksLost = 0;
  /** Per cell: the newest record held (`t_s`, first tick), for repeats. */
  private lcNewest = new Map<string, [number, number]>();
  /** Per cell: its tares and ends, oldest first (`tare` null: an end). */
  private lcTare = new Map<string, { t: number; tare: number | null }[]>();

  /** Apply one record. Returns true when the stream was reset. */
  apply(r: Record): boolean {
    switch (r.type) {
      case 'hello':
        return this.applyHello(r);
      case 'snap':
        if (this.hello && !this.problem) this.push(r);
        return false;
      case 'event':
        this.addEvent(r);
        return false;
      case 'load_cell':
        if (this.hello && !this.problem) this.addLoadCell(r);
        return false;
      case 'backlog_end':
        this.phase = 'live';
        this.version++;
        return false;
      case 'monitor': {
        // A new session (a second print, a restarted host): drop everything;
        // the new stream's hello follows.
        const reset = this.session !== null && r.session !== this.session;
        this.session = r.session;
        this.monitor = r;
        this.onMonitor?.(r);
        if (reset) {
          this.clear();
          this.epoch++;
        }
        this.version++;
        return reset;
      }
    }
  }

  /** A new connection to the monitor: its backlog comes first. */
  connected(): void {
    this.phase = 'backlog';
    this.version++;
  }

  private applyHello(h: Hello): boolean {
    const key = JSON.stringify(h);
    this.problem = formatProblem(h);
    if (key === this.helloKey) {
      this.phase = this.phase === 'live' ? 'live' : 'backlog';
      return false;
    }
    this.clear();
    this.hello = h;
    this.helloKey = key;
    this.epoch++;
    this.version++;
    return true;
  }

  clear(): void {
    this.hello = null;
    this.helloKey = '';
    this.t = [];
    this.seq = [];
    this.cols = new Map();
    this.rolling = new Map();
    this.events = [];
    this.last = null;
    this.dropped = 0;
    this.lc = { t: [], cols: new Map() };
    this.lcMarks = [];
    this.lcLost = 0;
    this.lcMarksLost = 0;
    this.lcNewest = new Map();
    this.lcTare = new Map();
    this.version++;
  }

  column(id: string, len = this.t.length): Num[] {
    let c = this.cols.get(id);
    if (!c) {
      c = new Array(len).fill(null);
      this.cols.set(id, c);
    }
    return c;
  }

  private addEvent(e: Event): void {
    const dup = this.events.some(
      (o) => o.t_s === e.t_s && o.message === e.message && o.source === e.source,
    );
    if (dup) return;
    const i = lowerBound(
      this.events.map((o) => o.t_s),
      e.t_s + 1e-12,
    );
    this.events.splice(i, 0, e);
    if (this.events.length > MAX_EVENTS) this.events.splice(0, this.events.length - MAX_EVENTS);
    this.version++;
  }

  /** Add one `load_cell` record: its readings as raw counts and as counts
   *  from the tare in force at each: the newest tare at or before it,
   *  until its approach's `end` (null outside an approach, so a
   *  LOAD_CELL_READ shows only raw counts). A record no newer than the
   *  newest held of its cell (a reconnect's backlog) is a repeat. */
  addLoadCell(r: LoadCellRec): void {
    const key: [number, number] = [r.t_s, r.ticks?.[0] ?? 0];
    const held = this.lcNewest.get(r.name);
    if (held && (key[0] < held[0] || (key[0] === held[0] && key[1] <= held[1]))) return;
    this.lcNewest.set(r.name, key);
    this.lcLost += num(r.dropped) ?? 0;
    this.lcMarksLost += num(r.marks_dropped) ?? 0;
    const marks = (r.marks ?? []).map((m) => ({ ...m, cell: r.name }));
    this.lcMarks.push(...marks);
    if (this.lcMarks.length > MAX_LC_MARKS) this.lcMarks.splice(0, this.lcMarks.length - MAX_LC_MARKS);
    // Tares and ends before the readings: a record's marks may come before
    // readings of a later record (and a tare in force before them all).
    let ctl = this.lcTare.get(r.name);
    if (!ctl) {
      ctl = [];
      this.lcTare.set(r.name, ctl);
    }
    for (const m of marks) {
      if (typeof m.t_s !== 'number' || (m.kind !== 'tare' && m.kind !== 'end')) continue;
      const tare = m.kind === 'tare' ? num(m.counts) : null;
      const at = lowerBound(
        ctl.map((c) => c.t),
        m.t_s + 1e-12,
      );
      ctl.splice(at, 0, { t: m.t_s, tare });
    }
    if (ctl.length > MAX_LC_MARKS) ctl.splice(0, ctl.length - MAX_LC_MARKS);
    const ctlT = ctl.map((c) => c.t);
    const s = this.lc;
    const raw = col.lc(r.name, 'raw');
    const force = col.lc(r.name, 'force');
    const column = (id: string) => {
      let c = s.cols.get(id);
      if (!c) {
        c = new Array(s.t.length).fill(null);
        s.cols.set(id, c);
      }
      return c;
    };
    column(raw);
    column(force);
    const times = r.sample_t_s ?? [];
    times.forEach((t, i) => {
      if (typeof t !== 'number' || !Number.isFinite(t)) return;
      const k = lowerBound(ctlT, t + 1e-12) - 1;
      const tare = k >= 0 ? ctl[k].tare : null;
      const v = num(r.counts?.[i]);
      // In time order: cells interleave, a reading is placed by its time.
      const n = s.t.length;
      const at = n && t < s.t[n - 1] ? lowerBound(s.t, t + 1e-12) : n;
      s.t.splice(at, 0, t);
      for (const [id, c] of s.cols) {
        c.splice(at, 0, id === raw ? v : id === force ? (v == null || tare == null ? null : v - tare) : null);
      }
    });
    if (s.t.length > MAX_LC_POINTS) {
      const k = Math.floor(s.t.length / 4);
      s.t.splice(0, k);
      for (const c of s.cols.values()) c.splice(0, k);
    }
    this.version++;
  }

  /** The tare in force for load cell `cell` at `t`: the newest tare at or
   *  before it, unless its approach ended since (null). */
  lcTareAt(cell: string, t: number): number | null {
    const ctl = this.lcTare.get(cell) ?? [];
    const k =
      lowerBound(
        ctl.map((c) => c.t),
        t + 1e-12,
      ) - 1;
    return k >= 0 ? ctl[k].tare : null;
  }

  /** Append one snapshot. A repeat (`seq` already held, as a reconnect's
   *  backlog may send) is ignored; `seq` or time going backwards by more
   *  than a backlog overlap means a new stream the monitor did not flag
   *  (an older monitor): the page resets, keeping the hello. */
  push(s: Snapshot): void {
    let n = this.t.length;
    const lastSeq = n ? this.seq[n - 1] : 0;
    if (n && (s.seq <= lastSeq || s.t_s < this.t[n - 1])) {
      // A repeat: a held seq at its held time, or a seq inside the held
      // span that thinning removed.
      const i = lowerBound(this.seq, s.seq);
      const held = i < n && this.seq[i] === s.seq;
      if (held ? Math.abs(this.t[i] - s.t_s) < 1e-6 : s.seq > this.seq[0] && s.t_s >= this.t[0]) return;
      const h = this.hello;
      const key = this.helloKey;
      this.clear();
      this.hello = h;
      this.helloKey = key;
      this.epoch++;
      n = 0;
    }
    if (n && this.phase === 'live' && s.seq > lastSeq + 1) this.dropped += s.seq - lastSeq - 1;
    this.t.push(s.t_s);
    this.seq.push(s.seq);
    const set = (id: string, v: Num) => this.column(id, this.t.length - 1).push(v);
    const m = s.motion ?? ({} as Snapshot['motion']);
    set(col.speed, num(m.speed_mm_s));
    set(col.ahead, num(m.ahead_s));
    set(col.merged, num(m.merged_share));
    const th = m.toolhead_mm ?? [];
    set(col.x, num(th[0]));
    set(col.y, num(th[1]));
    set(col.z, num(th[2]));
    set(col.ext, num(m.extruder_mm));
    set(col.segs, num(m.segments));
    set(col.segps, this.rate(col.segs));
    set(col.hold, num(s.tap?.hold_us));
    set(col.holdMax, num(s.tap?.hold_max_us));
    const devs = this.hello?.devices ?? [];
    (s.devices ?? []).forEach((d, i) => {
      const id = (k: string) => col.dev(i, k);
      set(id('queued'), num(d.queued_s));
      set(id('qmin'), num(d.queued_min_interval_s ?? d.queued_s));
      set(id('runmin'), num(d.min_queued_s));
      set(id('below'), num(d.below_guarantee_s));
      set(id('segs'), num(d.segments));
      set(id('segps'), this.rate(id('segs')));
      const l = d.link ?? ({} as Snapshot['devices'][0]['link']);
      set(id('txb'), num(l.tx_bytes));
      set(id('rxb'), num(l.rx_bytes));
      set(id('txm'), num(l.tx_msgs));
      set(id('rxm'), num(l.rx_msgs));
      set(id('tx'), this.rate(id('txb')));
      set(id('rx'), this.rate(id('rxb')));
      set(id('txmps'), this.rate(id('txm')));
      set(id('rxmps'), this.rate(id('rxm')));
      const c = d.clock ?? ({} as Snapshot['devices'][0]['clock']);
      set(id('ppm'), num(c.ppm));
      set(id('unc'), num(c.uncertainty_us));
      set(id('rtt'), num(c.rtt_us));
      // 1 s means: a single exchange is noisy.
      set(id('rttm'), this.mean(id('rtt.raw'), num(c.rtt_us)));
      set(id('uncm'), this.mean(id('unc.raw'), num(c.uncertainty_us)));
      const depth = devs[i]?.queue_depth || 0;
      (d.motors ?? []).forEach((mo, j) => {
        const o = num(mo.outstanding);
        // No run streams (queued_s null): an empty queue is not starving.
        set(col.motor(i, j, 'fill'), o === null || !depth || d.queued_s == null ? null : o / depth);
        set(col.motor(i, j, 'sps'), this.mean(col.motor(i, j, 'raw'), num(mo.steps_per_s)));
      });
    });
    (s.heaters ?? []).forEach((h, k) => {
      set(col.heater(k, 'temp'), num(h.temp_c));
      set(col.heater(k, 'target'), num(h.target_c));
      set(col.heater(k, 'duty'), num(h.duty));
    });
    (s.fans ?? []).forEach((f, k) => set(col.fan(k), num(f.duty)));
    // Columns this snapshot did not fill (a shorter list) get a gap.
    const len = this.t.length;
    for (const c of this.cols.values()) while (c.length < len) c.push(null);
    this.last = s;
    if (len > MAX_POINTS) this.thin();
    this.version++;
  }

  /** Rate of a counter column over the last RATE_WINDOW_S (the newest
   *  sample must already be pushed). */
  private rate(counter: string): Num {
    const c = this.column(counter);
    const n = this.t.length - 1;
    const v = c[n];
    if (v == null) return null;
    const j = Math.max(0, Math.min(n - 1, lowerBound(this.t, this.t[n] - RATE_WINDOW_S)));
    const dt = this.t[n] - this.t[j];
    const u = c[j];
    if (j >= n || u == null || dt < 0.2 || v < u) return null;
    return (v - u) / dt;
  }

  /** Mean of a value over the last RATE_WINDOW_S (kept off the plotted
   *  columns). */
  private mean(key: string, v: Num): Num {
    let r = this.rolling.get(key);
    if (!r) {
      r = [];
      this.rolling.set(key, r);
    }
    const now = this.t[this.t.length - 1];
    r.push({ t: now, v });
    while (r.length && r[0].t <= now - RATE_WINDOW_S) r.shift();
    let sum = 0;
    let k = 0;
    for (const p of r) {
      if (p.v != null) {
        sum += p.v;
        k++;
      }
    }
    return k ? sum / k : null;
  }

  private thin(): void {
    const half = Math.floor(this.t.length / 8) * 4;
    const pairs = (a: number[]) => {
      const out: number[] = [];
      for (let i = 0; i < half; i += 4) out.push(a[i], a[i + 3]);
      a.splice(0, half, ...out);
    };
    pairs(this.t);
    pairs(this.seq);
    for (const [id, c] of this.cols) {
      const out: Num[] = [];
      for (let i = 0; i < half; i += 4) {
        if (PICKED.has(id)) {
          out.push(c[i], c[i + 3]);
          continue;
        }
        let lo: Num = null;
        let hi: Num = null;
        for (let j = i; j < i + 4; j++) {
          const v = c[j];
          if (v == null) continue;
          if (lo === null || v < lo) lo = v;
          if (hi === null || v > hi) hi = v;
        }
        out.push(lo, hi);
      }
      c.splice(0, half, ...out);
    }
  }

  /** Prepend snapshots older than the oldest held (a zoom into the past,
   *  from `/history`). Returns how many were added. */
  prepend(snaps: Snapshot[]): number {
    if (!this.hello) return 0;
    const first = this.t.length ? this.t[0] : Infinity;
    const older = snaps.filter((s) => s.t_s < first).sort((a, b) => a.seq - b.seq);
    if (!older.length) return 0;
    const tmp = new Store();
    tmp.hello = this.hello;
    tmp.phase = 'backlog';
    for (const s of older) tmp.push(s);
    const n = tmp.t.length;
    this.t = tmp.t.concat(this.t);
    this.seq = tmp.seq.concat(this.seq);
    const ids = new Set([...this.cols.keys(), ...tmp.cols.keys()]);
    for (const id of ids) {
      const a = tmp.cols.get(id) ?? new Array(n).fill(null);
      const b = this.cols.get(id) ?? new Array(this.t.length - n).fill(null);
      this.cols.set(id, a.concat(b));
    }
    this.version++;
    return n;
  }

  /** The time span held, or null when empty. */
  span(): [number, number] | null {
    return this.t.length ? [this.t[0], this.t[this.t.length - 1]] : null;
  }
}
