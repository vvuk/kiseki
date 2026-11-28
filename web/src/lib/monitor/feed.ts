// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The connection to `kiseki-monitor --web`: WebSocket `/ws` with reconnect
// and backoff, and `/history` range requests.
import { parseLines, parseRecord } from '../telemetry/parse';
import type { Event, Snapshot } from '../telemetry/types';
import type { Store } from './store';

export type Link = 'connecting' | 'open' | 'reconnecting';

/** Reconnect delay after `attempt` failures, ms: 0.5 s doubling to 8 s. */
export function backoff(attempt: number): number {
  return Math.min(8000, 500 * 2 ** Math.max(0, attempt));
}

export function wsUrl(loc: Location = location): string {
  // The 10-minute window at full rate as far as the monitor holds it; the
  // monitor thins anything older to per-second minima and maxima.
  return (loc.protocol === 'https:' ? 'wss://' : 'ws://') + loc.host + '/ws?full_s=600&cap=20000';
}

export class Feed {
  link: Link = 'connecting';
  attempt = 0;
  /** ms epoch of the next reconnect attempt (for a countdown). */
  retryAt = 0;
  private ws: WebSocket | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private stopped = false;

  constructor(
    private store: Store,
    private onChange: () => void,
    private url = wsUrl(),
  ) {}

  start(): void {
    this.stopped = false;
    this.open();
  }

  stop(): void {
    this.stopped = true;
    if (this.timer) clearTimeout(this.timer);
    this.ws?.close();
    this.ws = null;
  }

  private open(): void {
    let ws: WebSocket;
    try {
      ws = new WebSocket(this.url);
    } catch {
      this.retry();
      return;
    }
    this.ws = ws;
    ws.onopen = () => {
      this.link = 'open';
      this.attempt = 0;
      this.store.connected();
      this.onChange();
    };
    ws.onmessage = (m) => {
      if (typeof m.data !== 'string') return;
      const r = parseRecord(m.data);
      if (r) this.store.apply(r);
    };
    ws.onclose = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.retry();
    };
    ws.onerror = () => ws.close();
  }

  private retry(): void {
    if (this.stopped) return;
    const d = backoff(this.attempt++);
    this.link = 'reconnecting';
    this.retryAt = Date.now() + d;
    this.onChange();
    this.timer = setTimeout(() => this.open(), d);
  }
}

/** Snapshots and events of [from, to] at about `points` samples. */
export async function fetchHistory(
  from: number,
  to: number,
  points = 2000,
): Promise<{ snaps: Snapshot[]; events: Event[] }> {
  // Two snapshots (minima, maxima) come back per step.
  const step = Math.max(0, (to - from) / Math.max(1, points / 2));
  const q = `/history?from=${from.toFixed(3)}&to=${to.toFixed(3)}&step=${step.toFixed(4)}`;
  const r = await fetch(q);
  if (!r.ok) throw new Error(`${q}: ${r.status}`);
  const recs = parseLines(await r.text());
  return {
    snaps: recs.filter((x): x is Snapshot => x.type === 'snap'),
    events: recs.filter((x): x is Event => x.type === 'event'),
  };
}
