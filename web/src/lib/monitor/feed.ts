// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The connection to `kiseki-monitor --web`: WebSocket `/ws` with reconnect
// and backoff, and `/history` range requests.
import { ReconnectingSocket } from '../socket';
import { parseLines, parseRecord } from '../telemetry/parse';
import type { Event, Snapshot } from '../telemetry/types';
import type { Store } from './store';

export type { Link } from '../socket';

export function wsUrl(loc: Location = location): string {
  // The 10-minute window at full rate as far as the monitor holds it; the
  // monitor thins anything older to per-second minima and maxima.
  return (loc.protocol === 'https:' ? 'wss://' : 'ws://') + loc.host + '/ws?full_s=600&cap=20000';
}

export class Feed {
  private sock: ReconnectingSocket;

  constructor(
    store: Store,
    onChange: () => void,
    url = wsUrl(),
  ) {
    this.sock = new ReconnectingSocket(
      {
        open: () => store.connected(),
        message: (data) => {
          const r = parseRecord(data);
          if (r) store.apply(r);
        },
        close: () => {},
        change: onChange,
      },
      url,
    );
  }

  get link() {
    return this.sock.link;
  }

  get attempt() {
    return this.sock.attempt;
  }

  get retryAt() {
    return this.sock.retryAt;
  }

  start(): void {
    this.sock.start();
  }

  stop(): void {
    this.sock.stop();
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
