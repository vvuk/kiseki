// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The login flow against a fake daemon: /api/auth, then /api/login, a 401,
// a server without the auth path, logout.
import { describe, expect, it, vi } from 'vitest';
import fixture from './api/fixture.json';
import { Auth, AUTH_TIMEOUT_MS, type Fetch } from './auth.svelte';
import { credential } from './credential';

/** A daemon that takes `good` (a token, or a password's credential) and
 *  keeps a cookie like a browser would. */
function daemon(good: string) {
  good = credential(good);
  let cookie = false;
  const calls: { url: string; method: string; body?: string; credentials?: string }[] = [];
  const f: Fetch = async (url, init) => {
    const method = init?.method ?? 'GET';
    calls.push({ url, method, body: init?.body, credentials: init?.credentials });
    const ans = (status: number, v: unknown = null) => ({ ok: status < 300, status, json: async () => v });
    if (url === '/api/auth') return ans(200, { required: true, ok: cookie, name: cookie ? 'phone' : null });
    if (url === '/api/login') {
      const t = (JSON.parse(init?.body ?? '{}') as { token?: string }).token;
      if (t !== good) return ans(401, { code: 'unauthorized', message: 'x', summary: null });
      cookie = true;
      return ans(204);
    }
    if (url === '/api/logout') {
      cookie = false;
      return ans(204);
    }
    return ans(404);
  };
  return { f, calls, drop: () => (cookie = false) };
}

describe('auth', () => {
  it('logs in with the right token only', async () => {
    const d = daemon('s3cret');
    const a = new Auth(d.f);
    expect(a.needed).toBe(false);
    await a.check();
    expect(a.needed).toBe(true);
    expect(await a.login('  ')).toBe(false);
    expect(a.failure).toMatch(/Enter the token or password/);
    expect(await a.login('wrong')).toBe(false);
    expect(a.failure).toMatch(/not valid/);
    expect(a.needed).toBe(true);
    expect(await a.login(' s3cret\n')).toBe(true);
    expect(a.failure).toBeNull();
    expect(a.needed).toBe(false);
    expect(a.status?.name).toBe('phone');
    const login = d.calls.filter((c) => c.url === '/api/login').at(-1)!;
    // A password goes as its credential, never as typed.
    expect(login).toEqual({
      url: '/api/login',
      method: 'POST',
      body: `{"token":"${credential('s3cret')}"}`,
      credentials: 'same-origin',
    });
    expect(login.body).not.toContain('s3cret');
    // The body is the fixture's LoginRequest shape.
    expect(Object.keys(JSON.parse(login.body!))).toEqual(Object.keys(fixture.login));
    // The token removed on the daemon: the next check asks for the login.
    d.drop();
    a.lost();
    await new Promise((r) => setTimeout(r, 0));
    expect(a.needed).toBe(true);
    await a.login('s3cret');
    await a.logout();
    expect(a.needed).toBe(true);
  });

  it('says so when the daemon slows down wrong guesses (429)', async () => {
    const f: Fetch = async (url) => {
      const ans = (status: number, v: unknown = null) => ({ ok: status < 300, status, json: async () => v });
      if (url === '/api/auth') return ans(200, { required: true, ok: false, name: null });
      return ans(429, { code: 'busy', message: 'x', summary: null });
    };
    const a = new Auth(f);
    await a.check();
    expect(await a.login('s3cret')).toBe(false);
    expect(a.failure).toMatch(/wait a few seconds/);
  });

  it('takes a 404 for no answer (not for "no login"), keeps state when unreachable', async () => {
    const a = new Auth(async () => ({ ok: false, status: 404, json: async () => null }));
    await a.check();
    // Nothing decided: no status, no login assumed needed, asked again.
    expect(a.status).toBeNull();
    expect(a.needed).toBe(false);
    expect(a.notFound).toBe(1);
    expect(a.problem).toMatch(/HTTP 404/);
    // A login form shown stays shown through a 404 (a proxy's).
    const shown = new Auth(async () => ({ ok: false, status: 404, json: async () => null }));
    shown.status = { required: true, ok: false, name: null };
    await shown.check();
    expect(shown.needed).toBe(true);
    const b = new Auth(async () => ({ ok: true, status: 200, json: async () => fixture.auth }));
    await b.check();
    expect(b.status).toEqual(fixture.auth);
    expect(b.answers).toBe(1);
    expect(b.notFound).toBe(0);
    // A 200 that is not an auth status is no answer either.
    const odd = new Auth(async () => ({ ok: true, status: 200, json: async () => ({ nope: 1 }) }));
    odd.status = { required: true, ok: false, name: null };
    await odd.check();
    expect(odd.needed).toBe(true);
    expect(odd.problem).toMatch(/Cannot reach the daemon/);
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    const c = new Auth(async () => {
      throw new Error('offline');
    });
    c.status = { required: true, ok: false, name: null };
    await c.check();
    expect(c.needed).toBe(true);
    expect(c.problem).toMatch(/Cannot reach the daemon/);
    vi.useRealTimers();
    expect(await c.login('x')).toBe(false);
    expect(c.failure).toMatch(/offline/);
  });

  it('treats only a 404 as "no login needed", and asks again after a backoff', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    try {
      let fail = true;
      const calls: string[] = [];
      const a = new Auth(async (url) => {
        calls.push(url);
        return fail
          ? { ok: false, status: 503, json: async () => null }
          : { ok: true, status: 200, json: async () => ({ required: true, ok: false, name: null }) };
      });
      a.status = { required: true, ok: false, name: null };
      await a.check();
      // A full connection pool or a restarting daemon must not hide the form.
      expect(a.needed).toBe(true);
      expect(a.problem).toMatch(/Cannot reach the daemon/);
      expect(calls.length).toBe(1);
      fail = false;
      await vi.advanceTimersByTimeAsync(500);
      expect(calls.length).toBe(2);
      expect(a.problem).toBeNull();
      expect(a.needed).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it('adds no request for a lost socket while its own retry is pending', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    try {
      const calls: string[] = [];
      const a = new Auth(async (url) => {
        calls.push(url);
        return { ok: false, status: 503, json: async () => null };
      });
      await a.check();
      expect(calls.length).toBe(1);
      // A socket that never opens closes again and again: no fetch each time.
      a.lost();
      a.lost();
      await vi.advanceTimersByTimeAsync(0);
      expect(calls.length).toBe(1);
      await vi.advanceTimersByTimeAsync(500);
      expect(calls.length).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  // Delta review finding 2: a hanging `/api/auth` piled one request per
  // socket loss until the browser's connections to the host were used up.
  it('keeps one /api/auth request at a time and gives a hanging one up', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    try {
      let started = 0;
      const signals: (AbortSignal | undefined)[] = [];
      const a = new Auth((_url, init) => {
        started++;
        signals.push(init?.signal);
        return new Promise(() => {});
      });
      void a.check();
      // Every socket loss while it hangs: no new request.
      for (let i = 0; i < 10; i++) a.lost();
      await vi.advanceTimersByTimeAsync(AUTH_TIMEOUT_MS - 1);
      expect(started).toBe(1);
      expect(signals[0]?.aborted).toBe(false);
      // Given up at the limit: aborted, said, asked again later.
      await vi.advanceTimersByTimeAsync(1);
      expect(signals[0]?.aborted).toBe(true);
      expect(a.problem).toMatch(/gave no answer in 10 s/);
      for (let i = 0; i < 10; i++) a.lost();
      await vi.advanceTimersByTimeAsync(8000);
      expect(started).toBe(2);
      // Never more than one running, however long it lasts.
      for (let k = 0; k < 5; k++) {
        for (let i = 0; i < 10; i++) a.lost();
        await vi.advanceTimersByTimeAsync(AUTH_TIMEOUT_MS + 8000);
      }
      expect(started).toBeLessThanOrEqual(8);
      expect(signals.slice(0, -1).every((s) => s?.aborted)).toBe(true);
    } finally {
      vi.useRealTimers();
    }
  });

  it('a check called while one runs is asked after it, once', async () => {
    let release: () => void = () => {};
    let n = 0;
    const a = new Auth(() => {
      n++;
      return new Promise((ok) => {
        release = () => ok({ ok: true, status: 200, json: async () => ({ required: true, ok: n > 1, name: null }) });
      });
    });
    const first = a.check();
    const second = a.check();
    const third = a.check();
    expect(n).toBe(1);
    release();
    await first;
    expect(a.needed).toBe(true);
    await Promise.resolve();
    await Promise.resolve();
    expect(n).toBe(2);
    release();
    await second;
    await third;
    // The fresh answer (after the change) stands.
    expect(a.needed).toBe(false);
    expect(n).toBe(2);
  });
});
