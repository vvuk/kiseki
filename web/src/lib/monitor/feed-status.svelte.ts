// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The monitor feed's last `monitor` record, per app, for the shell (a
// recording or a live daemon). Its own small module so the shell does
// not pull the monitor's code into the main chunk: the hub writes it.
//
// `recording` is the one thing that disables the emergency stop for "no
// printer": it is set only by the feed's own statement (a `monitor`
// record with `mode: "replay"`, which only `ks-printer replay` sends),
// never by the absence or failure of the API. A printer API that has
// answered this page always outranks the feed (a proxy may route
// `/monitor/` to another server than `/api/`):
//
//   recording = replaySaid && !apiSeen
//
// `replaySaid`: the feed's last record said `replay` (a `live` record
// drops it). `apiSeen`: the API socket has been open, or `/api/auth` has
// given an auth status, at any time since the page loaded (so also
// whenever the link is open now). Once a printer has answered, the page
// never calls itself a recording again until it is reloaded; a server
// swapped for a recording under an open page keeps its stop enabled, and
// a click then says "not sent" (the link is down).
import type { MonitorStatus } from '../telemetry/types';

export class FeedStatus {
  /** The last `monitor` record; kept after the feed closes. */
  status = $state.raw<MonitorStatus | null>(null);
  /** The feed's last record said `replay`. */
  private replaySaid = $state(false);
  /** A printer API answered this page (its socket opened, or an auth
   *  status arrived); never cleared. */
  apiSeen = $state(false);
  /** A probe (`probeFeed`) is open. */
  probing = false;

  /** This page plays a recording: the feed said so and no printer API
   *  has answered it (the stop, the pill and the banner follow this). */
  get recording(): boolean {
    return this.replaySaid && !this.apiSeen;
  }

  /** A `monitor` record arrived. */
  said(m: MonitorStatus | null): void {
    this.status = m;
    if (m) this.replaySaid = m.mode === 'replay';
  }

  /** The printer API answered (its socket opened, or an auth status):
   *  whatever the feed says, now or later, a printer is behind this
   *  page. */
  apiAnswered(): void {
    if (!this.apiSeen) this.apiSeen = true;
  }
}

/** What the probe needs of a WebSocket (tests pass a fake). */
export interface ProbeSocket {
  onmessage: ((m: { data: unknown }) => void) | null;
  onclose: (() => void) | null;
  onerror: (() => void) | null;
  close(): void;
}

/** The feed with no backlog: its first message is the `monitor` record. */
export function probeUrl(loc: { protocol: string; host: string } = location): string {
  return (loc.protocol === 'https:' ? 'wss://' : 'ws://') + loc.host + '/monitor/ws?full_s=0&every_s=0&cap=0';
}

/** How long a probe waits for the record before it gives up. */
export const PROBE_MS = 10_000;

/** Ask the monitor feed once what this server is (`said` with its
 *  `monitor` record), without the monitor's code: one WebSocket, closed
 *  after the first record, an error or `PROBE_MS`. One probe at a time;
 *  failures say nothing (the next `404` asks again). */
export function probeFeed(fs: FeedStatus, make: (url: string) => ProbeSocket = (u) => new WebSocket(u) as unknown as ProbeSocket, url = probeUrl()): void {
  if (fs.probing) return;
  let ws: ProbeSocket;
  try {
    ws = make(url);
  } catch {
    return;
  }
  fs.probing = true;
  const done = () => {
    if (!fs.probing) return;
    fs.probing = false;
    clearTimeout(timer);
    ws.onmessage = ws.onclose = ws.onerror = null;
    ws.close();
  };
  const timer = setTimeout(done, PROBE_MS);
  ws.onmessage = (m) => {
    try {
      const r = JSON.parse(String(m.data)) as MonitorStatus;
      if (r?.type === 'monitor' && (r.mode === 'live' || r.mode === 'replay')) fs.said(r);
    } catch {
      // Not a record: no statement.
    }
    done();
  };
  ws.onclose = done;
  ws.onerror = done;
}

const ALL = new WeakMap<object, FeedStatus>();

/** The feed status of an app. Call at component init, never inside a
 *  `$derived` (a state made inside a derived is not tracked by it). */
export function feedStatusFor(app: object): FeedStatus {
  let s = ALL.get(app);
  if (!s) {
    s = new FeedStatus();
    ALL.set(app, s);
  }
  return s;
}
