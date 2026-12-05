// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { readFileSync } from 'node:fs';
import { gunzipSync } from 'node:zlib';
import { describe, expect, it } from 'vitest';
import fixture from '../telemetry/fixture.json';
import { parseLines, parseRecord, formatProblem } from '../telemetry/parse';
import type { Hello, Record, Snapshot } from '../telemetry/types';
import { bucketMin, decimate, lowerBound } from './decimate';
import { backoff } from '../socket';
import { MAX_POINTS, Store, col } from './store';

const sample = gunzipSync(
  readFileSync(new URL('../../../../crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz', import.meta.url)),
).toString('utf8');
const records = parseLines(sample);
const hello = records.find((r) => r.type === 'hello') as Hello;
const snaps = records.filter((r): r is Snapshot => r.type === 'snap');

describe('parsing', () => {
  it('reads every line of the sample stream', () => {
    expect(records.length).toBe(sample.trim().split('\n').length);
    expect(hello.printer).toBe('trident-octopus-ebb36');
    expect(snaps.length).toBeGreaterThan(1000);
  });
  it('reads the Rust fixture', () => {
    for (const k of ['hello', 'snap', 'event', 'backlog_end'] as const) {
      expect(parseRecord(JSON.stringify(fixture[k]))?.type).toBe(k);
    }
  });
  it('ignores unknown fields and records, refuses bad JSON', () => {
    const r = parseRecord('{"type":"snap","seq":1,"t_s":0,"future":[1]}');
    expect(r?.type).toBe('snap');
    expect(parseRecord('{"type":"novel"}')).toBeNull();
    expect(parseRecord('{nope')).toBeNull();
  });
  it('names an unknown format', () => {
    expect(formatProblem(hello)).toBeNull();
    expect(formatProblem({ ...hello, format: 2 })).toMatch(/format 2/);
  });
});

function feed(store: Store, rs: Record[]) {
  for (const r of rs) store.apply(r);
}

describe('store', () => {
  it('takes the backlog, then live, deduping the seam by seq', () => {
    const s = new Store();
    s.connected();
    const cut = 800;
    feed(s, [hello, ...snaps.slice(0, cut)]);
    expect(s.phase).toBe('backlog');
    s.apply({ type: 'backlog_end' });
    expect(s.phase).toBe('live');
    // The live part repeats the last backlog snapshot.
    feed(s, snaps.slice(cut - 1));
    expect(s.t.length).toBe(snaps.length);
    expect(new Set(s.seq).size).toBe(s.seq.length);
    for (let i = 1; i < s.t.length; i++) expect(s.t[i]).toBeGreaterThan(s.t[i - 1]);
    expect(s.last?.seq).toBe(snaps[snaps.length - 1].seq);
  });

  it('keeps data on the same hello, clears on a different one', () => {
    const s = new Store();
    feed(s, [hello, ...snaps.slice(0, 50)]);
    expect(s.apply(hello)).toBe(false);
    expect(s.t.length).toBe(50);
    expect(s.apply({ ...hello, printer: 'other' })).toBe(true);
    expect(s.t.length).toBe(0);
  });

  it('shows nothing for an unknown format', () => {
    const s = new Store();
    feed(s, [{ ...hello, format: 99 }, ...snaps.slice(0, 10)]);
    expect(s.problem).toMatch(/format 99/);
    expect(s.t.length).toBe(0);
  });

  it('computes 1 s rates from counters and aligns every column', () => {
    const s = new Store();
    feed(s, [hello, ...snaps]);
    for (const c of s.cols.values()) expect(c.length).toBe(s.t.length);
    const segps = s.cols.get(col.segps)!.filter((v): v is number => v !== null);
    expect(Math.max(...segps)).toBeGreaterThan(10);
    // Fill is a share of the queue depth.
    const fill = s.cols.get(col.motor(0, 0, 'fill'))!.filter((v): v is number => v !== null);
    expect(fill.length).toBeGreaterThan(0);
    for (const f of fill) {
      expect(f).toBeGreaterThanOrEqual(0);
      expect(f).toBeLessThanOrEqual(1);
    }
  });

  it('counts dropped snapshots only in live data', () => {
    const s = new Store();
    feed(s, [hello, snaps[0], snaps[3]]);
    expect(s.dropped).toBe(0);
    s.apply({ type: 'backlog_end' });
    feed(s, [snaps[4], snaps[8]]);
    expect(s.dropped).toBe(snaps[8].seq - snaps[4].seq - 1);
  });

  const mon = (session: number) =>
    ({ type: 'monitor', mode: 'live', status: 'connected', ended: false, session, dropped: 0 }) as const;

  it('resets on a new monitor session (second print, same hello)', () => {
    const s = new Store();
    feed(s, [mon(1), hello, ...snaps.slice(0, 100)]);
    s.apply({ type: 'backlog_end' });
    const epoch = s.epoch;
    expect(s.apply(mon(1))).toBe(false);
    expect(s.apply(mon(2))).toBe(true);
    expect(s.t.length).toBe(0);
    expect(s.epoch).toBeGreaterThan(epoch);
    feed(s, [hello, snaps[0], snaps[1]]);
    expect(s.t.length).toBe(2);
    expect(s.last?.seq).toBe(snaps[1].seq);
  });

  it('resets when seq restarts with the same hello (no session from the monitor)', () => {
    const s = new Store();
    feed(s, [hello, ...snaps.slice(0, 100)]);
    s.apply({ type: 'backlog_end' });
    feed(s, [hello, { ...snaps[0], seq: 1, t_s: 0 }, { ...snaps[1], seq: 2, t_s: 0.05 }]);
    expect(s.t).toEqual([0, 0.05]);
    // A backlog repeat is not a reset.
    feed(s, [{ ...snaps[1], seq: 2, t_s: 0.05 }]);
    expect(s.t.length).toBe(2);
  });

  it('prepends older history', () => {
    const s = new Store();
    feed(s, [hello, ...snaps.slice(500)]);
    expect(s.prepend(snaps.slice(0, 600))).toBe(500);
    expect(s.t.length).toBe(snaps.length);
    for (const c of s.cols.values()) expect(c.length).toBe(s.t.length);
    for (let i = 1; i < s.t.length; i++) expect(s.t[i]).toBeGreaterThan(s.t[i - 1]);
  });

  it('stays bounded by thinning the oldest half', () => {
    const s = new Store();
    s.apply(hello);
    const base = snaps[0];
    for (let i = 0; i < MAX_POINTS + 10; i++) s.push({ ...base, seq: i + 1, t_s: i * 0.05 });
    expect(s.t.length).toBeLessThanOrEqual(MAX_POINTS);
    expect(s.t[0]).toBe(0);
    for (const c of s.cols.values()) expect(c.length).toBe(s.t.length);
  });

  it('thinning keeps every minimum and maximum', () => {
    const s = new Store();
    s.apply(hello);
    const base = snaps.find((x) => x.devices[0]?.queued_s != null)!;
    const total = 3 * MAX_POINTS;
    for (let i = 0; i < total; i++) {
      const d = { ...base.devices[0], queued_min_interval_s: i === 1001 ? 0.001 : 0.3 };
      s.push({ ...base, seq: i + 1, t_s: i * 0.05, devices: [d, ...base.devices.slice(1)], tap: { ...base.tap, hold_us: i === 2002 ? 900 : 5 } });
    }
    expect(s.t.length).toBeLessThanOrEqual(MAX_POINTS);
    const q = s.cols.get(col.dev(0, 'qmin'))!.filter((v): v is number => v !== null);
    expect(Math.min(...q)).toBe(0.001);
    expect(Math.max(...(s.cols.get(col.hold)! as number[]))).toBe(900);
    for (let i = 1; i < s.t.length; i++) expect(s.t[i]).toBeGreaterThan(s.t[i - 1]);
  });

  it('dedupes events and keeps them in time order', () => {
    const s = new Store();
    const evs = records.filter((r) => r.type === 'event');
    feed(s, [hello, ...evs, ...evs]);
    expect(s.events.length).toBe(evs.length);
  });
});

describe('decimation', () => {
  const t = Array.from({ length: 12000 }, (_, i) => i * 0.05);
  const y = t.map((x, i) => (i === 5001 ? -5 : Math.sin(x)));
  it('passes small ranges through', () => {
    const [xs, ys] = decimate(t, [y], 0, 100, 400);
    expect(xs.length).toBe(100);
    expect(ys[3]).toBe(y[3]);
  });
  it('bounds the point count and keeps a one-sample dip', () => {
    const [xs, ys] = decimate(t, [y], 0, t.length, 400);
    expect(xs.length).toBeLessThanOrEqual(800);
    expect(Math.min(...(ys as number[]))).toBe(-5);
    for (let i = 1; i < xs.length; i++) expect(xs[i]).toBeGreaterThan(xs[i - 1]);
  });
  it('keeps gaps as gaps', () => {
    const g = y.map((v, i) => (i < 6000 ? null : v));
    const [, ys] = decimate(t, [g], 0, t.length, 100);
    expect(ys[0]).toBeNull();
  });
  it('finds per-bucket minima and indices', () => {
    expect(lowerBound(t, 1)).toBe(20);
    const m = bucketMin(t, y, 0, t[t.length - 1], 10);
    expect(m[4]).toBe(-5);
  });
  it('backs off to 8 s', () => {
    expect(backoff(0)).toBe(500);
    expect(backoff(10)).toBe(8000);
  });
});
