// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The login seen by the browser's other tabs (stage 3 delta review,
// finding 5).
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Auth, AUTH_SIGNAL_KEY, NEEDED_POLL_MS, type Fetch } from './auth.svelte';
import { credential } from './credential';

/** A daemon that takes `good`, with one cookie for every tab. */
function daemon(good: string) {
  let cookie = false;
  const calls: { url: string }[] = [];
  const f: Fetch = async (url, init) => {
    calls.push({ url });
    const ans = (status: number, v: unknown = null) => ({ ok: status < 300, status, json: async () => v });
    if (url === '/api/auth') return ans(200, { required: true, ok: cookie, name: cookie ? 'phone' : null });
    if (url === '/api/login') {
      if ((JSON.parse(init?.body ?? '{}') as { token?: string }).token !== credential(good)) return ans(401);
      cookie = true;
      return ans(204);
    }
    return ans(404);
  };
  return { f, calls, drop: () => (cookie = false) };
}

afterEach(() => localStorage.clear());

describe('auth across tabs', () => {
  // Delta review finding 5: another tab stayed "Not logged in" after this
  // browser logged in again.
  it('asks again when another tab logs in, when shown, and by a slow poll while a login is needed', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] });
    const d = daemon('s3cret');
    const a = new Auth(d.f);
    const stop = a.listen(window);
    try {
      await a.check();
      expect(a.needed).toBe(true);
      // Another tab logs in (the cookie is the browser's): its signal.
      await new Auth(d.f).login('s3cret');
      expect(localStorage.getItem(AUTH_SIGNAL_KEY)).not.toBeNull();
      window.dispatchEvent(new StorageEvent('storage', { key: AUTH_SIGNAL_KEY, newValue: '2' }));
      await vi.advanceTimersByTimeAsync(0);
      expect(a.needed).toBe(false);
      // Logged out elsewhere, no signal seen: the poll finds it.
      d.drop();
      await a.check();
      expect(a.needed).toBe(true);
      await new Auth(d.f).login('s3cret');
      const asked = d.calls.filter((c) => c.url === '/api/auth').length;
      await vi.advanceTimersByTimeAsync(NEEDED_POLL_MS);
      expect(d.calls.filter((c) => c.url === '/api/auth').length).toBe(asked + 1);
      expect(a.needed).toBe(false);
      // Visible again while a login is needed: asked.
      d.drop();
      await a.check();
      await new Auth(d.f).login('s3cret');
      document.dispatchEvent(new Event('visibilitychange'));
      await vi.advanceTimersByTimeAsync(0);
      expect(a.needed).toBe(false);
      // Not needed: no poll.
      const n = d.calls.length;
      await vi.advanceTimersByTimeAsync(NEEDED_POLL_MS * 3);
      expect(d.calls.length).toBe(n);
    } finally {
      stop();
      vi.useRealTimers();
    }
  });
});
