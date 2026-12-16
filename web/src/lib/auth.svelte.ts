// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The API token or password of a daemon on the network: the page asks
// `GET /api/auth` whether it must log in; `POST /api/login` with the token,
// or the password's credential (hashed in the page, `credential.ts`, its
// own chunk: loaded at the first login, not with the main chunk), sets
// an `HttpOnly` cookie that the browser sends with the WebSocket handshake
// and uploads. The page never keeps the token or password itself. No answer
// (any status that is not an auth status, `404` included, or a network
// error) changes nothing but the problem line: it is asked again with the
// socket's backoff, forever. One request at a time, each given up after
// `AUTH_TIMEOUT_MS` (a hung `/api/auth` must not hold the browser's few
// connections to the host, which the page's other requests need). While
// a login is needed the page asks again every `NEEDED_POLL_MS`, when it
// becomes visible, and at once when another tab of this browser logs in
// or out (`AUTH_SIGNAL_KEY`). Whether a page plays a recording is never
// decided here (`FeedStatus.recording`: the feed's own statement).
import { AUTH_PATH, LOGIN_PATH, LOGOUT_PATH, type AuthStatus } from './api/types';
import { backoff } from './socket';

/** What the store needs of `fetch` (tests pass a fake). */
export type Fetch = (
  url: string,
  init?: { method?: string; body?: string; headers?: Record<string, string>; credentials?: 'same-origin'; cache?: 'no-store'; signal?: AbortSignal },
) => Promise<{ ok: boolean; status: number; json(): Promise<unknown> }>;

/** How long one `/api/auth` request may take before it counts as no
 *  answer. */
export const AUTH_TIMEOUT_MS = 10_000;
/** While a login is needed: how often the page asks whether it still is
 *  (a login in another tab of this browser sets the cookie here too). */
export const NEEDED_POLL_MS = 30_000;
/** The `localStorage` key a login or log out bumps, so the browser's
 *  other tabs ask `/api/auth` again (its value is a counter, no secret). */
export const AUTH_SIGNAL_KEY = 'kiseki.auth-changed';

export class Auth {
  /** The last answer of `/api/auth`; null before the first. */
  status = $state<AuthStatus | null>(null);
  /** Why the last login failed. */
  failure = $state<string | null>(null);
  /** The daemon answered something other than an auth status (a `5xx`
   *  while it restarts, a proxy's error): shown, and asked again. */
  problem = $state<string | null>(null);
  busy = $state(false);
  /** How many real auth statuses arrived (each one says a printer API
   *  answers this page: a recording's state is dropped on it). */
  answers = $state(0);
  /** How many `404`s it answered (a proxy without its daemon, or
   *  `ks-printer replay`): the app then asks the monitor feed whether it
   *  plays a recording. Says nothing by itself. */
  notFound = $state(0);
  private attempt = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** The slow re-ask while a login is needed. */
  private pollTimer: ReturnType<typeof setTimeout> | null = null;
  /** The `/api/auth` request running, and the one waiting for it. */
  private inflight: Promise<void> | null = null;
  private queued: Promise<void> | null = null;

  constructor(private fetchFn: Fetch = (u, i) => fetch(u, i)) {}

  /** The page must log in before it can use the daemon. */
  get needed(): boolean {
    return this.status !== null && this.status.required && !this.status.ok;
  }

  /** Ask the server. Anything that is not an auth status is not an
   *  answer, whatever its status (a `404` from a proxy whose daemon is
   *  restarting, from `ks-printer replay`, a `5xx`), a network error or
   *  no answer in `AUTH_TIMEOUT_MS`: the last known status stands (so a
   *  login form is never hidden wrongly; before the first answer no
   *  login is assumed needed), the problem is shown, and the question is
   *  asked again with the socket's backoff, however often it fails.
   *  One request at a time: called while one runs, a fresh one follows
   *  it (at most one waits), so a caller that just changed the cookie
   *  gets an answer that saw the change. */
  check(): Promise<void> {
    if (!this.inflight) return this.ask();
    this.queued ??= this.inflight.then(() => {
      this.queued = null;
      return this.ask();
    });
    return this.queued;
  }

  private ask(): Promise<void> {
    const p = this.request().finally(() => {
      if (this.inflight === p) this.inflight = null;
    });
    this.inflight = p;
    return p;
  }

  private async request(): Promise<void> {
    const ctl = typeof AbortController === 'undefined' ? null : new AbortController();
    let late = false;
    try {
      // The status and its body, both within the limit (a body that
      // never ends holds the connection as much as a missing answer).
      const r = await new Promise<{ ok: boolean; status: number; body: unknown }>((ok, no) => {
        // Given up after the limit: the request is aborted (its
        // connection freed), and the answer is not waited for even if the
        // fetch ignores the signal.
        const t = setTimeout(() => {
          late = true;
          ctl?.abort();
          no(new Error('timeout'));
        }, AUTH_TIMEOUT_MS);
        this.fetchFn(AUTH_PATH, { credentials: 'same-origin', cache: 'no-store', signal: ctl?.signal })
          .then(async (v) => ({ ok: v.ok, status: v.status, body: v.ok ? await v.json() : null }))
          .then(
            (v) => (clearTimeout(t), ok(v)),
            (e) => (clearTimeout(t), no(e)),
          );
      });
      if (!r.ok) {
        if (r.status === 404) this.notFound++;
        this.unreachable(r.status);
        return;
      }
      const s = r.body as Partial<AuthStatus> | null;
      if (s && typeof s.required === 'boolean' && typeof s.ok === 'boolean') {
        this.attempt = 0;
        this.problem = null;
        this.answers++;
        this.status = { required: s.required, ok: s.ok, name: s.name ?? null };
        if (this.needed) this.poll();
      } else this.unreachable(r.status);
    } catch {
      this.unreachable(late ? 'timeout' : null);
    }
  }

  /** While a login is needed: ask again later (one pending timer). */
  private poll(): void {
    if (this.pollTimer) return;
    this.pollTimer = setTimeout(() => {
      this.pollTimer = null;
      if (this.needed) void this.check();
    }, NEEDED_POLL_MS);
  }

  /** Note an answer that was not an auth status and ask again later (one
   *  pending retry: the socket's backoff paces it). */
  private unreachable(status: number | null | 'timeout'): void {
    this.problem =
      status === null
        ? 'Cannot reach the daemon.'
        : status === 'timeout'
          ? `Cannot reach the daemon: /api/auth gave no answer in ${AUTH_TIMEOUT_MS / 1000} s; asking again.`
          : `Cannot reach the daemon: /api/auth answered HTTP ${status}; asking again.`;
    if (this.timer) return;
    const d = backoff(this.attempt++);
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.check();
    }, d);
  }

  /** Log in with `entered`, a token or the password (hashed before it
   *  is sent); `true` when the daemon took it. */
  async login(entered: string): Promise<boolean> {
    this.failure = null;
    // Blank: only the characters `credential.ts` drops (ASCII spaces).
    if (!/[^ \t\n\f\r]/.test(entered)) {
      this.failure = 'Enter the token or password.';
      return false;
    }
    this.busy = true;
    try {
      const { credential } = await import('./credential');
      const t = credential(entered);
      const r = await this.fetchFn(LOGIN_PATH, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ token: t }),
        credentials: 'same-origin',
      });
      if (r.status === 401) {
        this.failure = 'That token or password is not valid on this printer.';
        return false;
      }
      if (r.status === 429) {
        // The daemon slows down wrong guesses (about one a second).
        this.failure = 'Too many wrong tokens or passwords were tried: wait a few seconds and try again.';
        return false;
      }
      if (!r.ok) {
        this.failure = `The daemon refused the login (HTTP ${r.status}).`;
        return false;
      }
      this.signal();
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
    this.signal();
    await this.check();
  }

  /** Tell this browser's other tabs that the login changed. */
  private signal(): void {
    try {
      localStorage.setItem(AUTH_SIGNAL_KEY, String((Number(localStorage.getItem(AUTH_SIGNAL_KEY)) || 0) + 1));
    } catch {
      // No storage: the other tabs find out by their own poll.
    }
  }

  /** Ask again when another tab logs in or out, and when the page
   *  becomes visible while a login is needed. Returns the unlisten. */
  listen(win: Window = window): () => void {
    const onStorage = (e: StorageEvent) => {
      if (e.key === AUTH_SIGNAL_KEY) void this.check();
    };
    const onVisible = () => {
      if (win.document.visibilityState === 'visible' && this.needed) void this.check();
    };
    win.addEventListener('storage', onStorage);
    win.document.addEventListener('visibilitychange', onVisible);
    win.addEventListener('focus', onVisible);
    return () => {
      win.removeEventListener('storage', onStorage);
      win.document.removeEventListener('visibilitychange', onVisible);
      win.removeEventListener('focus', onVisible);
    };
  }

  /** A connection or request was refused or lost: the token may have been
   *  removed; ask again (the login form follows if it was). */
  lost(): void {
    // While `/api/auth` itself gives no answer, its own paced retry asks
    // again, and a request already running answers this loss too: a
    // socket failing every few seconds adds no requests.
    if (this.timer || this.inflight) return;
    void this.check();
  }
}

/** The page's one store. */
export const auth = new Auth();
