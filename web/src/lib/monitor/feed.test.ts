// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The feed's path (the same on the monitor and through the daemon) and the
// banner text after a lost connection: 401, 404 (--no-telemetry), 503
// (busy or failed), no answer at all.
import { describe, expect, it } from 'vitest';
import { MONITOR_HISTORY_PATH, probeFeed, wsUrl, type ProbeFetch } from './feed';

function answering(status: number, body = ''): { f: ProbeFetch; urls: string[] } {
  const urls: string[] = [];
  const f: ProbeFetch = async (url) => {
    urls.push(url);
    return { ok: status >= 200 && status < 300, status, text: async () => body };
  };
  return { f, urls };
}

describe('feed', () => {
  it('uses the /monitor/ paths on whichever server served the page', () => {
    expect(wsUrl({ protocol: 'http:', host: 'printer:8780' })).toBe('ws://printer:8780/monitor/ws?full_s=600&cap=20000');
    expect(wsUrl({ protocol: 'https:', host: 'p' })).toBe('wss://p/monitor/ws?full_s=600&cap=20000');
  });

  it('says nothing when the monitor answers', async () => {
    const a = answering(200);
    expect(await probeFeed(a.f)).toBeNull();
    expect(a.urls).toEqual([`${MONITOR_HISTORY_PATH}?from=0&to=0`]);
  });

  it("shows the daemon's 503 message for a failed feed", async () => {
    const msg = 'the monitor failed (injected): restart the daemon to get it back';
    const p = await probeFeed(answering(503, JSON.stringify({ code: 'io', message: msg })).f);
    expect(p).toEqual({ status: 503, message: msg });
    // A 503 without an API body (a proxy in front): a fixed text.
    const q = await probeFeed(answering(503, '<html>unavailable</html>').f);
    expect(q).toEqual({ status: 503, message: 'The monitor is not available right now.' });
    // A 502 from a proxy in front: the status named.
    const r = await probeFeed(answering(502, '<html>bad gateway</html>').f);
    expect(r).toEqual({ status: 502, message: 'The monitor feed answered 502.' });
  });

  it('names a refused token, --no-telemetry and a server that does not answer', async () => {
    expect((await probeFeed(answering(401).f))?.message).toContain('Connect to see the monitor');
    expect((await probeFeed(answering(404).f))?.message).toContain('--no-telemetry');
    const down: ProbeFetch = async () => {
      throw new Error('network');
    };
    expect(await probeFeed(down)).toEqual({ status: 0, message: 'The server that served this page does not answer.' });
    const busy = await probeFeed(
      answering(503, JSON.stringify({ code: 'busy', message: 'too many monitor connections (8)' })).f,
    );
    expect(busy).toEqual({ status: 503, message: 'too many monitor connections (8)' });
  });
});
