// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// Stage 3 fix round, finding 1: one `404` from `/api/auth` (a proxy whose
// daemon restarts) disabled the emergency stop for good. The page now
// never decides "no printer" from the API: whatever `/api/auth` answers,
// the socket keeps running and the stop stays enabled; only the monitor
// feed's own `mode: "replay"` disables it, and an API answer or a live
// feed drops that at once.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { flushSync } from 'svelte';
import fixture from '../api/fixture.json';
import { ApiClient } from '../api/client';
import { Auth, type Fetch } from '../auth.svelte';
import { FakeSocket } from '../calibration/testkit';
import { FeedStatus, feedStatusFor, PROBE_MS, probeFeed, probeUrl, type ProbeSocket } from '../monitor/feed-status.svelte';
import type { MonitorStatus } from '../telemetry/types';
import { App } from './app.svelte';
import { followServer } from './follow.svelte';
import { stopOff } from './status';

const REPLAY: MonitorStatus = { type: 'monitor', mode: 'replay', status: 'playing', ended: false, session: 1, dropped: 0 };
const LIVE: MonitorStatus = { ...REPLAY, mode: 'live' };

/** `/api/auth` answering `answer.status` (a network error for `null`). */
function server() {
  const answer: { status: number | null; body: unknown } = { status: 404, body: null };
  let asked = 0;
  const f: Fetch = async () => {
    asked++;
    if (answer.status === null) throw new TypeError('Failed to fetch');
    const s = answer.status;
    return { ok: s < 300, status: s, json: async () => answer.body };
  };
  return { answer, f, asked: () => asked };
}

const roots: (() => void)[] = [];
beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  for (const r of roots.splice(0)) r();
  vi.useRealTimers();
});

function follow(auth: Auth, feed: FeedStatus) {
  const app = { started: 0, stopped: 0, followAuth: (needed: boolean) => (needed ? app.stopped++ : app.started++) };
  const probe = vi.fn();
  const loc = { hash: '' };
  roots.push($effect.root(() => followServer(app, auth, feed, probe, loc)));
  flushSync();
  return { app, probe, loc };
}

/** Let the pending retry of `/api/auth` run (the backoff's longest wait). */
async function retry() {
  await vi.advanceTimersByTimeAsync(8000);
  flushSync();
}

describe('following the server', () => {
  it('keeps asking /api/auth and keeps the stop enabled through every status and a network error', async () => {
    const sv = server();
    const auth = new Auth(sv.f);
    const feed = new FeedStatus();
    const { app, probe } = follow(auth, feed);
    expect(app.started).toBe(1);
    const asked: number[] = [];
    for (const status of [404, 404, 401, 403, 500, 502, 503, null, 404]) {
      sv.answer.status = status;
      sv.answer.body = status === 401 ? { code: 'unauthorized' } : null;
      if (asked.length === 0) await auth.check();
      else await retry();
      flushSync();
      asked.push(sv.asked());
      // Never an answer: no login assumed, the problem said, the socket
      // never stopped, the stop enabled.
      expect(auth.status, String(status)).toBeNull();
      expect(auth.needed).toBe(false);
      expect(auth.problem, String(status)).toMatch(/Cannot reach the daemon/);
      expect(app.stopped).toBe(0);
      expect(feed.recording).toBe(false);
      expect(stopOff(feed.recording, auth.needed)).toBe(false);
    }
    // Every failure was asked again (paced by the backoff, at most 8 s).
    for (let i = 1; i < asked.length; i++) expect(asked[i]).toBeGreaterThan(asked[i - 1]);
    // The 404s asked the feed what this server is.
    expect(probe.mock.calls.length).toBeGreaterThanOrEqual(3);
    // The daemon is back: the answer is taken, nothing is asked again.
    sv.answer.status = 200;
    sv.answer.body = fixture.auth;
    await retry();
    expect(auth.status).toEqual(fixture.auth);
    expect(auth.problem).toBeNull();
    const n = sv.asked();
    await retry();
    expect(sv.asked()).toBe(n);
  });

  it('a recording only by the feed\'s own word; an API answer or a live feed drops it at once', async () => {
    const sv = server();
    const auth = new Auth(sv.f);
    const feed = new FeedStatus();
    const { app, probe, loc } = follow(auth, feed);
    await auth.check();
    flushSync();
    expect(probe).toHaveBeenCalledTimes(1);
    // The feed says replay: the stop is off, the page opens on Monitor.
    feed.said(REPLAY);
    flushSync();
    expect(feed.recording).toBe(true);
    expect(stopOff(feed.recording, auth.needed)).toBe(true);
    expect(loc.hash).toBe('#/monitor');
    // Further 404s while known to be a recording: no more probes, and the
    // socket still is not stopped.
    await retry();
    expect(probe).toHaveBeenCalledTimes(1);
    expect(app.stopped).toBe(0);
    // `/api/auth` answers (the proxy has a daemon again): dropped.
    sv.answer.status = 200;
    sv.answer.body = fixture.auth;
    await retry();
    expect(feed.recording).toBe(false);
    expect(stopOff(feed.recording, auth.needed)).toBe(false);
    // Delta review finding 1: a printer API answered, so a later replay
    // statement (a proxy routing `/monitor/` elsewhere) counts for
    // nothing: the stop stays enabled, and no more probes.
    feed.said(REPLAY);
    flushSync();
    expect(feed.recording).toBe(false);
    expect(stopOff(feed.recording, auth.needed)).toBe(false);
    sv.answer.status = 404;
    await auth.check();
    await retry();
    expect(probe).toHaveBeenCalledTimes(1);
    expect(feed.recording).toBe(false);
  });

  it('a live record drops a replay statement', () => {
    const feed = new FeedStatus();
    feed.said(REPLAY);
    expect(feed.recording).toBe(true);
    feed.said(LIVE);
    expect(feed.recording).toBe(false);
  });

  it('a replay record never disables the stop while or after the API socket is open (delta review 1)', () => {
    const sockets: FakeSocket[] = [];
    const app = new App(
      (h) =>
        new ApiClient(h, 'ws://test/api/ws', () => {
          const s = new FakeSocket();
          sockets.push(s);
          return s;
        }),
      () => {},
    );
    const feed = feedStatusFor(app);
    app.start();
    sockets[0].onopen?.();
    expect(app.link).toBe('open');
    // The feed (routed to a recording) says replay while the link is open.
    feed.said(REPLAY);
    expect(feed.recording).toBe(false);
    expect(stopOff(feed.recording, false)).toBe(false);
    // The link drops (a daemon restart): still a printer, the stop stays
    // enabled (a click says "not sent"), and a replay record now counts
    // for nothing either.
    sockets[0].onclose?.();
    expect(app.link).not.toBe('open');
    expect(feed.recording).toBe(false);
    feed.said(REPLAY);
    expect(feed.recording).toBe(false);
    app.stop();
  });

  it('drops a recording when the API socket opens', () => {
    const sockets: FakeSocket[] = [];
    const app = new App(
      (h) =>
        new ApiClient(h, 'ws://test/api/ws', () => {
          const s = new FakeSocket();
          sockets.push(s);
          return s;
        }),
      () => {},
    );
    const feed = feedStatusFor(app);
    feed.said(REPLAY);
    app.start();
    expect(feed.recording).toBe(true);
    sockets[0].onopen?.();
    expect(feed.recording).toBe(false);
    app.stop();
  });

  it('probes the feed once: its first record, closed after it, an error or the time limit', () => {
    const made: (ProbeSocket & { closed: number; url: string })[] = [];
    const make = (url: string) => {
      const w = { url, closed: 0, onmessage: null, onclose: null, onerror: null, close: () => w.closed++ } as ProbeSocket & { closed: number; url: string };
      made.push(w);
      return w;
    };
    expect(probeUrl({ protocol: 'https:', host: 'h:1' })).toBe('wss://h:1/monitor/ws?full_s=0&every_s=0&cap=0');
    const fs = new FeedStatus();
    probeFeed(fs, make, 'u');
    // One at a time.
    probeFeed(fs, make, 'u');
    expect(made).toHaveLength(1);
    made[0].onmessage!({ data: JSON.stringify(REPLAY) });
    expect(fs.recording).toBe(true);
    expect(made[0].closed).toBe(1);
    // A first message that is not the record: no statement, closed.
    probeFeed(fs, make, 'u');
    made[1].onmessage!({ data: '{"type":"hello"}' });
    expect(made[1].closed).toBe(1);
    expect(fs.recording).toBe(true);
    // Refused (a proxy's 404): closed, nothing said.
    probeFeed(fs, make, 'u');
    made[2].onerror!();
    expect(made[2].closed).toBe(1);
    // No answer at all: given up after the limit.
    probeFeed(fs, make, 'u');
    vi.advanceTimersByTime(PROBE_MS);
    expect(made[3].closed).toBe(1);
    probeFeed(fs, make, 'u');
    expect(made).toHaveLength(5);
    made[4].onmessage!({ data: JSON.stringify(LIVE) });
    expect(fs.recording).toBe(false);
  });

  it('the stop is off only for a recording or a needed login', () => {
    expect(stopOff(false, false)).toBe(false);
    expect(stopOff(true, false)).toBe(true);
    expect(stopOff(false, true)).toBe(true);
  });
});
