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

export class ReconnectingSocket {
  link: Link = 'connecting';
  attempt = 0;
  /** ms epoch of the next reconnect attempt (for a countdown). */
  retryAt = 0;
  /** The open socket, to send on. */
  ws: SocketLike | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;

  constructor(
    private handlers: SocketHandlers,
    private url: string,
    private make: (url: string) => SocketLike = (u) => new WebSocket(u) as unknown as SocketLike,
  ) {}

  start(): void {
    this.stopped = false;
    this.link = 'connecting';
    this.attempt = 0;
    this.handlers.change();
    this.open();
  }

  /** Close for good (until `start`): the link becomes `closed` at once,
   *  so nothing shows it as open or reconnecting after a log out. */
  stop(): void {
    this.stopped = true;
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
    ws.onopen = () => {
      if (this.ws !== ws) return;
      this.link = 'open';
      this.attempt = 0;
      this.handlers.open();
      this.handlers.change();
    };
    ws.onmessage = (m) => {
      if (typeof m.data === 'string') this.handlers.message(m.data);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.handlers.close();
      this.retry();
    };
    ws.onerror = () => ws.close();
  }

  private retry(): void {
    if (this.stopped) return;
    const d = backoff(this.attempt++);
    this.link = 'reconnecting';
    this.retryAt = Date.now() + d;
    this.handlers.change();
    this.timer = setTimeout(() => this.open(), d);
  }
}
