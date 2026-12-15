// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The login flow against a fake daemon: /api/auth, then /api/login, a 401,
// a server without the auth path, logout.
import { describe, expect, it, vi } from 'vitest';
import fixture from './api/fixture.json';
import { Auth, type Fetch } from './auth.svelte';

/** A daemon that takes `good` and keeps a cookie like a browser would. */
function daemon(good: string) {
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
    expect(a.failure).toMatch(/Enter the token/);
    expect(await a.login('wrong')).toBe(false);
    expect(a.failure).toMatch(/not valid/);
    expect(a.needed).toBe(true);
    expect(await a.login(' s3cret\n')).toBe(true);
    expect(a.failure).toBeNull();
    expect(a.needed).toBe(false);
    expect(a.status?.name).toBe('phone');
    const login = d.calls.filter((c) => c.url === '/api/login').at(-1)!;
    expect(login).toEqual({ url: '/api/login', method: 'POST', body: '{"token":"s3cret"}', credentials: 'same-origin' });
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

  it('needs nothing from a server without the path, keeps state when unreachable', async () => {
    const a = new Auth(async () => ({ ok: false, status: 404, json: async () => null }));
    await a.check();
    expect(a.status).toEqual({ required: false, ok: true, name: null });
    expect(a.needed).toBe(false);
    const b = new Auth(async () => ({ ok: true, status: 200, json: async () => fixture.auth }));
    await b.check();
    expect(b.status).toEqual(fixture.auth);
    // A 200 that is not an auth status is no answer either.
    const odd = new Auth(async () => ({ ok: true, status: 200, json: async () => ({ nope: 1 }) }));
    odd.status = { required: true, ok: false, name: null };
    await odd.check();
    expect(odd.needed).toBe(true);
    expect(odd.problem).toBeNull();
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
});
