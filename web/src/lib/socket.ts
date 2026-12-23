// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// A WebSocket with reconnect and backoff, shared by the daemon API client
// and the monitor feed.

/** `closed`: the page stopped the socket (`stop`, a log out); nothing
 *  connects until `start`. */
export type Link = 'connecting' | 'open' | 'reconnecting' | 'closed';

/** Reconnect delay after `attempt` failures, ms: 0.5 s doubling to 8 s. */
export function backoff(attempt: number): number {
  return Math.min(8000, 500 * 2 ** Math.max(0, attempt));
}

/** What the socket needs of a WebSocket (tests pass a fake). */
export interface SocketLike {
  onopen: (() => void) | null;
  onmessage: ((m: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
  onerror: (() => void) | null;
  send(data: string): void;
  close(): void;
}

export interface SocketHandlers {
  /** A (new) connection is open. */
  open(): void;
  /** A text frame arrived. */
  message(data: string): void;
  /** The connection was lost; a retry follows unless stopped. */
  close(): void;
  /** `link`, `attempt` or `retryAt` changed. */
  change(): void;
}

/** How long a connection attempt may take before it is given up: a lost
 *  packet can leave one waiting for minutes. */
export const CONNECT_MS = 10_000;

/** How long `serverAnswers` waits. */
export const ANSWER_MS = 5000;

/** False only when the server that served this page is known to be away:
 *  the request failed on the network. Any HTTP answer, an error too, and
 *  no answer within `ANSWER_MS` are no reason to hold back the socket
 *  (the emergency stop goes over it). A file of the web app is asked for:
 *  the daemon checks no token there, so a wrong one is not a guess that
 *  slows it down. With the page's credentials, and a redirect taken as
 *  the answer: a proxy with a login of its own must not look like a
 *  server that is away. */
export async function serverAnswers(): Promise<boolean> {
  const ctl = new AbortController();
  const timer = setTimeout(() => ctl.abort(), ANSWER_MS);
  try {
    await fetch('/favicon.svg', { credentials: 'same-origin', redirect: 'manual', cache: 'no-store', signal: ctl.signal });
    return true;
  } catch {
    return ctl.signal.aborted;
  } finally {
    clearTimeout(timer);
  }
}

/** The first connection is opened at once. A reconnect first asks over
 *  HTTP whether the server is there (`ready`): Firefox delays each further
 *  WebSocket to an address by a time that grows with every failed one, up
 *  to many seconds and also after a reload of the page. */
export class ReconnectingSocket {
  link: Link = 'connecting';
  attempt = 0;
  /** ms epoch of the next reconnect attempt (for a countdown). */
  retryAt = 0;
  /** The open socket, to send on. */
  ws: SocketLike | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;
  /** Counts `start` and `stop`: a check that began before one is void. */
  private run = 0;
  private make: (url: string) => SocketLike;
  private ready: (() => Promise<boolean>) | null;

  constructor(
    private handlers: SocketHandlers,
    private url: string,
    /** Tests pass a fake socket; it is reopened without a check unless
     *  they pass `ready` too. */
    make?: (url: string) => SocketLike,
    ready?: () => Promise<boolean>,
  ) {
    this.make = make ?? ((u) => new WebSocket(u) as unknown as SocketLike);
    this.ready = ready ?? (make ? null : serverAnswers);
  }

  start(): void {
    this.stopped = false;
    this.run++;
    this.link = 'connecting';
    this.attempt = 0;
    this.handlers.change();
    this.open();
  }

  /** Close for good (until `start`): the link becomes `closed` at once,
   *  so nothing shows it as open or reconnecting after a log out. */
  stop(): void {
    this.stopped = true;
    this.run++;
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
    // Clear the reference first: a close() that fires onclose at once then
    // fails the identity check and does not report a lost connection.
    const ws = this.ws;
    this.ws = null;
    ws?.close();
    this.link = 'closed';
    this.attempt = 0;
    this.handlers.change();
  }

  private open(): void {
    let ws: SocketLike;
    try {
      ws = this.make(this.url);
    } catch {
      this.retry();
      return;
    }
    this.ws = ws;
    const lost = () => {
      clearTimeout(limit);
      if (this.ws !== ws) return;
      this.ws = null;
      this.handlers.close();
      this.retry();
    };
    const limit = setTimeout(() => {
      // Lost first: the close() of a hung attempt may report late.
      lost();
      ws.close();
    }, CONNECT_MS);
    ws.onopen = () => {
      clearTimeout(limit);
      if (this.ws !== ws) return;
      this.link = 'open';
      this.attempt = 0;
      this.handlers.open();
      this.handlers.change();
    };
    ws.onmessage = (m) => {
      if (typeof m.data === 'string') this.handlers.message(m.data);
    };
    ws.onclose = lost;
    ws.onerror = () => ws.close();
  }

  private retry(): void {
    if (this.stopped) return;
    const d = backoff(this.attempt++);
    this.link = 'reconnecting';
    this.retryAt = Date.now() + d;
    this.handlers.change();
    this.timer = setTimeout(() => void this.reopen(), d);
  }

  private async reopen(): Promise<void> {
    if (this.ready) {
      const run = this.run;
      const up = await this.ready();
      if (run !== this.run) return;
      if (!up) {
        this.retry();
        return;
      }
    }
    this.open();
  }
}
