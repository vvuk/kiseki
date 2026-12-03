// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The connection to `kiseki-printer`: WebSocket `/api/ws` (one JSON message
// per text frame), requests matched to their answers by id, subscriptions
// kept across a reconnect.
import { backoff } from '../monitor/feed';
import {
  API_VERSION,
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

export type Link = 'connecting' | 'open' | 'reconnecting';

/** The daemon's WebSocket for a page it serves. */
export function apiUrl(loc: { protocol: string; host: string } = location): string {
  return (loc.protocol === 'https:' ? 'wss://' : 'ws://') + loc.host + WS_PATH;
}

/** A refused or failed request: branch on `code`. */
export class ApiFailure extends Error {
  code: ErrorCode;
  summary: Summary | null;
  constructor(e: ApiError) {
    super(e.message);
    this.name = 'ApiFailure';
    this.code = e.code;
    this.summary = e.summary;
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
    return ['state', 'event', 'console', 'job'].includes(o.topic) && typeof o.data === 'object' && o.data !== null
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

/** What the client needs of a WebSocket (tests pass a fake). */
export interface SocketLike {
  onopen: (() => void) | null;
  onmessage: ((m: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
  onerror: (() => void) | null;
  send(data: string): void;
  close(): void;
}

export interface Handlers {
  /** A (new) connection said hello: everything held from before is stale. */
  hello(h: Hello): void;
  note(n: Notification): void;
  /** `link`, `attempt` or `retryAt` changed. */
  change(): void;
}

interface Pending {
  resolve(v: unknown): void;
  reject(e: Error): void;
}

export class ApiClient {
  link: Link = 'connecting';
  attempt = 0;
  /** ms epoch of the next reconnect attempt (for a countdown). */
  retryAt = 0;
  hello: Hello | null = null;
  private ws: SocketLike | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;
  private nextId = 1;
  private pending = new Map<number, Pending>();
  private topics = new Set<Topic>();

  constructor(
    private handlers: Handlers,
    private url: string = apiUrl(),
    private make: (url: string) => SocketLike = (u) => new WebSocket(u) as unknown as SocketLike,
  ) {}

  start(): void {
    this.stopped = false;
    this.open();
  }

  stop(): void {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    const ws = this.ws;
    this.ws = null;
    ws?.close();
    this.failPending('the page closed the connection');
  }

  /** Send a request; the promise settles with its answer (an
   *  [`ApiFailure`] for an error answer or a lost connection). */
  call<M extends Method>(method: M, params: Methods[M]['params']): Promise<Methods[M]['result']> {
    const ws = this.ws;
    if (!ws || this.link !== 'open') {
      return Promise.reject(new ApiFailure({ code: 'io', message: 'not connected to the daemon', summary: null }));
    }
    const id = this.nextId++;
    const req: Request<M> = { id, method, params };
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve: resolve as (v: unknown) => void, reject });
      try {
        ws.send(JSON.stringify(req));
      } catch {
        this.pending.delete(id);
        reject(new ApiFailure({ code: 'io', message: 'the connection to the daemon is closed', summary: null }));
      }
    });
  }

  /** Subscribe now and again after every reconnect. */
  subscribe(topics: Topic[]): void {
    for (const t of topics) this.topics.add(t);
    if (this.link === 'open') void this.call('subscribe', { topics }).catch(() => {});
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
      this.link = 'open';
      this.attempt = 0;
      this.handlers.change();
    };
    ws.onmessage = (m) => {
      if (typeof m.data !== 'string') return;
      const msg = parseMessage(m.data);
      if (msg) this.receive(msg);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.failPending('the connection to the daemon was lost');
      this.retry();
    };
    ws.onerror = () => ws.close();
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
    if (msg.error) p.reject(new ApiFailure(msg.error));
    else p.resolve(msg.result);
  }

  private failPending(message: string): void {
    const all = [...this.pending.values()];
    this.pending.clear();
    for (const p of all) p.reject(new ApiFailure({ code: 'io', message, summary: null }));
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
