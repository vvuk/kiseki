// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Temperatures chart's history: the page's own samples, the monitor's
// backlog put in front of them once, and telemetry off said honestly.
import { describe, expect, it, vi } from 'vitest';
import { Objects } from '../../api/objects';
import { ALL } from '../../api/objects-testkit';
import { BACKFILL_TIMEOUT_MS, HeatHistory, KEEP_S, monotonicWallS, trackKey, type FeedSocket } from './heat-history.svelte';

function objs(over: Record<string, unknown> = {}) {
  const v = new Map<string, Record<string, unknown>>([
    ['heaters.bed', { ...ALL['heaters.bed'], ...over }],
    ['sensors.chamber', ALL['sensors.chamber']],
    ['fans.part', { ...ALL['fans.part'], duty: 0.4 }],
  ]);
  return new Objects(1, 1, v as never, [...v.keys()], true);
}

class Sock implements FeedSocket {
  onmessage: ((e: { data: unknown }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  closed = false;
  close() {
    this.closed = true;
  }
  push(r: unknown) {
    this.onmessage?.({ data: JSON.stringify(r) });
  }
}

const snap = (t: number, temp: number, target: number) => ({ type: 'snap', seq: t, t_s: t, heaters: [{ temp_c: temp, target_c: target, duty: 0 }], fans: [{ duty: 0.25, set_duty: 0.25, forced: false }] });

describe('heat history', () => {
  it('samples the heaters and sensors, one column per series, and keeps two hours', () => {
    let now = 1000;
    const h = new HeatHistory(undefined, undefined, () => now);
    h.sample(objs());
    now += 1;
    h.sample(objs({ temp: 61, target: 70 }));
    expect(h.t).toEqual([1000, 1001]);
    expect(h.cols.get(trackKey({ kind: 'heater', name: 'bed', field: 'temp' }))).toEqual([59.8, 61]);
    expect(h.cols.get(trackKey({ kind: 'heater', name: 'bed', field: 'target' }))).toEqual([60, 70]);
    expect(h.cols.get(trackKey({ kind: 'sensor', name: 'chamber', field: 'temp' }))).toEqual([31, 31]);
    expect(h.tracks.map(trackKey)).toEqual(['heater:bed:temp', 'heater:bed:target', 'sensor:chamber:temp', 'fan:part:duty']);
    expect(h.cols.get('fan:part:duty')).toEqual([40, 40]);
    now += KEEP_S + 1;
    h.sample(objs());
    expect(h.t).toEqual([now]);
  });

  it('puts the monitor backlog before the first sample, mapped onto the wall clock', async () => {
    let now = 5000;
    const sock = new Sock();
    let url = '';
    const h = new HeatHistory((u) => ((url = u), sock), async () => null, () => now);
    h.sample(objs());
    now = 5010;
    h.backfill();
    expect(url).toMatch(/\/monitor\/ws\?full_s=0&every_s=2&cap=7200$/);
    expect(h.telemetry).toEqual({ state: 'loading' });
    sock.push({ type: 'monitor', mode: 'live', status: 'ok', ended: false, session: 1, dropped: 0 });
    sock.push({ type: 'hello', heaters: ['bed'], fans: ['part'], format: 1 });
    // t_s 100..120: the newest (120) is "now" (5010): 100 -> 4990.
    for (const t of [100, 105, 110, 120]) sock.push(snap(t, t / 2, 60));
    sock.push({ type: 'backlog_end' });
    expect(sock.closed).toBe(true);
    // 4990, 4995 are before the first sample (5000); 5000 and 5010 not.
    expect(h.t).toEqual([4990, 4995, 5000]);
    expect(h.cols.get('heater:bed:temp')).toEqual([50, 52.5, 59.8]);
    expect(h.cols.get('sensor:chamber:temp')).toEqual([null, null, 31]);
    expect(h.cols.get('fan:part:duty')).toEqual([25, 25, 40]);
    expect(h.telemetry).toEqual({ state: 'done', from: 4990 });
    // Once per page.
    h.backfill();
    expect(h.telemetry.state).toBe('done');
  });

  it('says why when telemetry is off', async () => {
    const sock = new Sock();
    const h = new HeatHistory(() => sock, async () => ({ status: 404, message: 'Telemetry is off on this daemon (ks-printer started with --no-telemetry).' }));
    h.backfill();
    sock.onclose?.();
    await new Promise((r) => setTimeout(r, 0));
    expect(h.telemetry).toEqual({ state: 'off', why: 'Telemetry is off on this daemon (ks-printer started with --no-telemetry).' });
  });
});

describe('heat history: review of K-845', () => {
  it('records a gap (nulls), not the held values, while the state is not live', () => {
    let now = 1000;
    const h = new HeatHistory(undefined, undefined, () => now);
    const live = objs({ temp: 70 });
    const app = { storeLive: true, objs: { narrow: () => live } };
    (h as unknown as { app: unknown }).app = app;
    h.sample();
    app.storeLive = false;
    now += 1;
    h.sample();
    expect(h.cols.get(trackKey({ kind: 'heater', name: 'bed', field: 'temp' }))).toEqual([70, null]);
  });

  it('gives up a backlog that never ends, and says so', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      const sock = new Sock();
      const h = new HeatHistory(() => sock, async () => null, () => 1000);
      h.backfill();
      expect(h.telemetry.state).toBe('loading');
      vi.advanceTimersByTime(BACKFILL_TIMEOUT_MS + 1);
      for (let i = 0; i < 10; i++) await Promise.resolve();
      expect(h.telemetry).toEqual({ state: 'off', why: "The monitor's history did not arrive within 15 s." });
      expect(sock.closed).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps time ascending when the wall clock steps back', () => {
    const now = vi.spyOn(Date, 'now').mockReturnValue(5_000_000);
    const clock = monotonicWallS();
    const a = clock();
    now.mockReturnValue(1_000);
    expect(clock()).toBeGreaterThanOrEqual(a);
    now.mockRestore();
  });
});
