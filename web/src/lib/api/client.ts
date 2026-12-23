// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The connection to `ks-printer`: WebSocket `/api/ws` (one JSON message
// per text frame), requests matched to their answers by id, subscriptions
// kept across a reconnect.
import { ReconnectingSocket, type Link, type SocketLike } from '../socket';
import {
  API_VERSION,
  TOPICS,
  WS_PATH,
  type ApiError,
  type ErrorCode,
  type Hello,
  type Method,
  type Methods,
  type Notification,
  type Request,
  type ServerMessage,
  type Summary,
  type Topic,
} from './types';

export type { Link, SocketLike };

/** The daemon's WebSocket for a page it serves. */
export function apiUrl(loc: { protocol: string; host: string } = location): string {
  return (loc.protocol === 'https:' ? 'wss://' : 'ws://') + loc.host + WS_PATH;
}

export type Delivery = 'answered' | 'unsent' | 'lost';

/** A refused or failed request: branch on `code`. */
export class ApiFailure extends Error {
  code: ErrorCode;
  summary: Summary | null;
  /** `answered`: the daemon's error answer; `unsent`: no connection to
   *  send it on (code `io`); `lost`: sent, but the answer was lost with
   *  the connection, so the daemon may or may not have acted (code `io`). */
  delivery: Delivery;
  /** The error's `data` when the daemon sent one (a `conflict`'s current
   *  text and hash), else undefined. */
  data: unknown;
  constructor(e: ApiError, delivery: Delivery = 'answered') {
    super(e.message);
    this.name = 'ApiFailure';
    this.code = e.code;
    this.summary = e.summary;
    this.delivery = delivery;
    this.data = e.data;
  }
}

/** One received frame: a message, or null for anything that is not one
 *  (bad JSON, a shape this page does not know). Unknown fields are kept
 *  but never read. */
export function parseMessage(text: string): ServerMessage | null {
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return null;
  }
  if (typeof v !== 'object' || v === null || Array.isArray(v)) return null;
  const o = v as { type?: unknown; topic?: unknown; id?: unknown; data?: unknown };
  if (o.type === 'hello') return v as Hello;
  if (typeof o.topic === 'string') {
    return (TOPICS as readonly string[]).includes(o.topic) && typeof o.data === 'object' && o.data !== null
      ? (v as Notification)
      : null;
  }
  if ('id' in o && (typeof o.id === 'number' || o.id === null)) return v as ServerMessage;
  return null;
}

/** Why a hello cannot be used, or null when it can. */
export function apiProblem(h: Hello): string | null {
  if (h.api === API_VERSION) return null;
  return (
    `The daemon speaks API version ${h.api}; this page understands version ${API_VERSION}. ` +
    'Rebuild the web app from the same Kiseki version as the daemon (see web/README.md).'
  );
}

export interface Handlers {
  /** A (new) connection said hello: everything held from before is stale. */
  hello(h: Hello): void;
  note(n: Notification): void;
  /** `link`, `attempt` or `retryAt` changed. */
  change(): void;
  /** The connection closed or could not be opened (a refused token among
   *  the reasons: a browser does not see the handshake's status). */
  closed?(): void;
  /** The daemon answered a request, whoever sent it, with an error. */
  refused?(e: ApiError): void;
}

interface Pending {
  resolve(v: unknown): void;
  reject(e: Error): void;
}

export class ApiClient {
  hello: Hello | null = null;
  private sock: ReconnectingSocket;
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private topics = new Set<Topic>();

  constructor(
    private handlers: Handlers,
    url: string = apiUrl(),
    make: (url: string) => SocketLike = (u) => new WebSocket(u) as unknown as SocketLike,
  ) {
    this.sock = new ReconnectingSocket(
      {
        open: () => {},
        message: (data) => {
          const msg = parseMessage(data);
          if (msg) this.receive(msg);
        },
        close: () => {
          this.failPending('the connection to the daemon was lost');
          this.handlers.closed?.();
        },
        change: () => this.handlers.change(),
      },
      url,
      make,
    );
  }

  get link(): Link {
    return this.sock.link;
  }

  get attempt(): number {
    return this.sock.attempt;
  }

  /** ms epoch of the next reconnect attempt (for a countdown). */
  get retryAt(): number {
    return this.sock.retryAt;
  }

  start(): void {
    this.sock.start();
  }

  stop(): void {
    this.sock.stop();
    this.failPending('the page closed the connection');
  }

  /** Send a request; the promise settles with its answer (an
   *  [`ApiFailure`] for an error answer or a lost connection). */
  call<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result']> {
    const ws = this.sock.ws;
    if (!ws || this.link !== 'open') {
      return Promise.reject(new ApiFailure({ code: 'io', message: 'not connected to the daemon', summary: null }, 'unsent'));
    }
    const id = this.nextId++;
    const req: Request<M> = { id, method, params };
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      try {
        ws.send(JSON.stringify(req));
      } catch {
        this.pending.delete(id);
        reject(new ApiFailure({ code: 'io', message: 'the connection to the daemon is closed', summary: null }, 'unsent'));
      }
    });
  }

  /** Subscribe now and again after every reconnect. */
  subscribe(topics: Topic[]): void {
    for (const t of topics) this.topics.add(t);
    if (this.link === 'open') void this.call('subscribe', { topics }).catch(() => {});
  }

  private receive(msg: ServerMessage): void {
    if ('type' in msg) {
      this.hello = msg;
      this.handlers.hello(msg);
      if (this.topics.size > 0) void this.call('subscribe', { topics: [...this.topics] }).catch(() => {});
      return;
    }
    if ('topic' in msg) {
      this.handlers.note(msg);
      return;
    }
    if (msg.id === null) return;
    const p = this.pending.get(msg.id);
    if (!p) return;
    this.pending.delete(msg.id);
    if (msg.error) {
      this.handlers.refused?.(msg.error);
      p.reject(new ApiFailure(msg.error));
    }
    else p.resolve(msg.result);
  }

  private failPending(message: string): void {
    const all = [...this.pending.values()];
    this.pending.clear();
    for (const p of all) p.reject(new ApiFailure({ code: 'io', message, summary: null }, 'lost'));
  }

}
