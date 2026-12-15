// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The API token of a daemon on the network
//: the page asks
// `GET /api/auth` whether it must log in; `POST /api/login` with the token
// sets an `HttpOnly` cookie that the browser sends with the WebSocket
// handshake and uploads. The page never keeps the token itself. A server
// without `/api/auth` (`ks-printer replay`) needs no login.
import { AUTH_PATH, LOGIN_PATH, LOGOUT_PATH, type AuthStatus } from './api/types';
import { backoff } from './socket';

/** What the store needs of `fetch` (tests pass a fake). */
export type Fetch = (
  url: string,
  init?: { method?: string; body?: string; headers?: Record<string, string>; credentials?: 'same-origin'; cache?: 'no-store' },
) => Promise<{ ok: boolean; status: number; json(): Promise<unknown> }>;

const NONE_NEEDED: AuthStatus = { required: false, ok: true, name: null };

export class Auth {
  /** The last answer of `/api/auth`; null before the first. */
  status = $state<AuthStatus | null>(null);
  /** Why the last login failed. */
  failure = $state<string | null>(null);
  /** The daemon answered something other than an auth status (a `5xx`
   *  while it restarts, a proxy's error): shown, and asked again. */
  problem = $state<string | null>(null);
  busy = $state(false);
  private attempt = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(private fetchFn: Fetch = (u, i) => fetch(u, i)) {}

  /** The page must log in before it can use the daemon. */
  get needed(): boolean {
    return this.status !== null && this.status.required && !this.status.ok;
  }

  /** Ask the server. Only a `404` (a server without the path, such as
   *  `ks-printer replay`) means no login is needed. Anything else that
   *  is not an auth status is not an answer: the last known status stands
   *  (so a login form is never hidden wrongly), "cannot reach the daemon"
   *  is shown, and the question is asked again with the socket's backoff. */
  async check(): Promise<void> {
    try {
      const r = await this.fetchFn(AUTH_PATH, { credentials: 'same-origin', cache: 'no-store' });
      if (r.status === 404) {
        this.attempt = 0;
        this.problem = null;
        this.status = NONE_NEEDED;
        return;
      }
      if (!r.ok) {
        this.unreachable();
        return;
      }
      const s = (await r.json()) as Partial<AuthStatus>;
      if (typeof s.required === 'boolean' && typeof s.ok === 'boolean') {
        this.attempt = 0;
        this.problem = null;
        this.status = { required: s.required, ok: s.ok, name: s.name ?? null };
      }
    } catch {
      this.unreachable();
    }
  }

  /** Note an answer that was not an auth status and ask again later (one
   *  pending retry: the socket's backoff paces it). */
  private unreachable(): void {
    this.problem = 'Cannot reach the daemon.';
    if (this.timer) return;
    const d = backoff(this.attempt++);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.check();
    }, d);
  }

  /** Log in with `token`; `true` when the daemon took it. */
  async login(token: string): Promise<boolean> {
    this.failure = null;
    const t = token.trim();
    if (!t) {
      this.failure = 'Enter the token.';
      return false;
    }
    this.busy = true;
    try {
      const r = await this.fetchFn(LOGIN_PATH, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: t }),
        credentials: 'same-origin',
      });
      if (r.status === 401) {
        this.failure = 'That token is not valid on this printer.';
        return false;
      }
      if (!r.ok) {
        this.failure = `The daemon refused the login (HTTP ${r.status}).`;
        return false;
      }
      await this.check();
      return !this.needed;
    } catch (e) {
      this.failure = `No answer from the daemon: ${e instanceof Error ? e.message : String(e)}`;
      return false;
    } finally {
      this.busy = false;
    }
  }

  /** Forget the cookie (this browser only; the token stays valid). */
  async logout(): Promise<void> {
    try {
      await this.fetchFn(LOGOUT_PATH, { method: 'POST', credentials: 'same-origin' });
    } catch {
      // Checked below either way.
    }
    await this.check();
  }

  /** A connection or request was refused or lost: the token may have been
   *  removed; ask again (the login form follows if it was). */
  lost(): void {
    // While `/api/auth` itself gives no answer, its own paced retry asks
    // again: a socket failing every few seconds adds no requests.
    if (this.timer) return;
    void this.check();
  }}

/** The page's one store. */
export const auth = new Auth();
