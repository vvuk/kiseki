// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The connection to `kiseki-monitor --web`: WebSocket `/monitor/ws` with
// reconnect and backoff, and `/monitor/history` range requests. Both paths
// work on either server: `kiseki-monitor --web` answers them itself, and
// `kiseki-printer` forwards them to the monitor on its host
// (docs/daemon-front-door-proposal.md section 4), `502` when none runs.
import { ReconnectingSocket } from '../socket';
import { parseLines, parseRecord } from '../telemetry/parse';
import type { Event, Snapshot } from '../telemetry/types';
import type { Store } from './store';

export type { Link } from '../socket';

/** The feed's WebSocket path. */
export const MONITOR_WS_PATH = '/monitor/ws';
/** The history range's path. */
export const MONITOR_HISTORY_PATH = '/monitor/history';

export function wsUrl(loc: { protocol: string; host: string } = location): string {
  // The 10-minute window at full rate as far as the monitor holds it; the
  // monitor thins anything older to per-second minima and maxima.
  return (loc.protocol === 'https:' ? 'wss://' : 'ws://') + loc.host + MONITOR_WS_PATH + '?full_s=600&cap=20000';
}

/** What `probeFeed` needs of `fetch` (tests pass a fake). */
export type ProbeFetch = (
  url: string,
  init?: { credentials?: 'same-origin'; cache?: 'no-store' },
) => Promise<{ ok: boolean; status: number; text(): Promise<string> }>;

/** Why the feed cannot be opened, for the page's banner. */
export interface FeedProblem {
  /** The HTTP status (0: no answer). */
  status: number;
  message: string;
}

/** Ask why the feed's WebSocket closed: a browser does not tell a page
 *  the status of a refused handshake, so the history path (the same
 *  server, the same token check, the same monitor behind it) is asked
 *  for an empty range. `null`: it answers, so the monitor is there and
 *  the page just reconnects. */
export async function probeFeed(fetcher: ProbeFetch = fetch): Promise<FeedProblem | null> {
  let r;
  try {
    r = await fetcher(`${MONITOR_HISTORY_PATH}?from=0&to=0`, { credentials: 'same-origin', cache: 'no-store' });
  } catch {
    return { status: 0, message: 'The server that served this page does not answer.' };
  }
  if (r.ok) return null;
  let text = '';
  try {
    text = await r.text();
  } catch {
    // The status alone, below.
  }
  let message = '';
  try {
    const v = JSON.parse(text) as { message?: unknown };
    if (typeof v.message === 'string') message = v.message;
  } catch {
    // Not an API error body.
  }
  switch (r.status) {
    case 401:
      return { status: 401, message: 'Log in to see the monitor.' };
    case 404:
      return { status: 404, message: 'This server does not forward the monitor (kiseki-printer started with --no-monitor).' };
    case 502:
      return { status: 502, message: message || 'kiseki-monitor is not running (start it with kiseki-monitor --web).' };
    case 503:
      return { status: 503, message: message || 'Too many monitor connections.' };
    default:
      return { status: r.status, message: message || `The monitor feed answered ${r.status}.` };
  }
}

export class Feed {
  private sock: ReconnectingSocket;

  constructor(
    store: Store,
    onChange: () => void,
    url = wsUrl(),
    onLost: () => void = () => {},
  ) {
    this.sock = new ReconnectingSocket(
      {
        open: () => store.connected(),
        message: (data) => {
          const r = parseRecord(data);
          if (r) store.apply(r);
        },
        close: onLost,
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
  const q = `${MONITOR_HISTORY_PATH}?from=${from.toFixed(3)}&to=${to.toFixed(3)}&step=${step.toFixed(4)}`;
  const r = await fetch(q, { credentials: 'same-origin' });
  if (!r.ok) throw new Error(`${q}: ${r.status}`);
  const recs = parseLines(await r.text());
  return {
    snaps: recs.filter((x): x is Snapshot => x.type === 'snap'),
    events: recs.filter((x): x is Event => x.type === 'event'),
  };
}
