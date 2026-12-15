// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Display state shared by every chart on the monitor page: the time
// window, pause, zoom, hidden devices, and the redraw tick.
import { auth } from '../auth.svelte';
import type { Link } from '../socket';
import { Feed, fetchHistory, probeFeed, wsUrl, type FeedProblem } from './feed';
import { Store } from './store';
import type { Snapshot } from '../telemetry/types';

export const WINDOWS: { label: string; s: number }[] = [
  { label: '30 s', s: 30 },
  { label: '2 min', s: 120 },
  { label: '10 min', s: 600 },
  { label: 'All', s: Infinity },
];

export class MonitorView {
  store = new Store();
  feed: Feed;
  /** Moves on every redraw of the live data (at most 20 per second). */
  tick = $state(0);
  /** Moves on a stream reset or a colour change: charts are rebuilt. */
  epoch = $state(0);
  link = $state<Link>('connecting');
  windowS = $state(120);
  paused = $state(false);
  zoom = $state<[number, number] | null>(null);
  hidden = $state<number[]>([]);
  loading = $state(false);
  note = $state<string | null>(null);
  /** Why the feed is not open (`404`: telemetry off; `503`: busy, or the
   *  feed failed until the daemon restarts), asked after every lost or
   *  refused connection; cleared when the feed opens. */
  away = $state<FeedProblem | null>(null);
  /** The snapshot the page's numbers show: the newest, frozen while
   *  paused (charts, header, bars and tables stop together). */
  snap = $state.raw<Snapshot | null>(null);
  /** Shown range, fixed while paused or zoomed. */
  range = $state<[number, number]>([0, 1]);
  private seen = -1;
  private epochSeen = 0;
  private raf = 0;
  private lastDraw = 0;
  /** Oldest time `/history` was asked for this stream (nothing older
   *  than what it answered exists), and the request in flight. */
  private fetchedFrom = Infinity;
  private inflight: Promise<void> | null = null;
  /** Probes asked after a lost feed (the banner takes the latest's). */
  private probes = 0;

  constructor() {
    this.feed = new Feed(
      this.store,
      () => {
        this.link = this.feed.link;
        if (this.link === 'open') this.away = null;
      },
      wsUrl(),
      () => this.lost(),
    );
  }

  /** The feed closed or was refused: the token may be gone (the login
   *  form follows) or the feed off or failed (the banner says so). The
   *  socket's backoff bounds how often this asks. */
  private lost(): void {
    auth.lost();
    // Two probes from two closes may answer out of order: only the
    // latest is shown.
    const seq = ++this.probes;
    void probeFeed().then((p) => {
      if (seq === this.probes && this.feed.link !== 'open') this.away = p;
    });
  }

  start(): void {
    this.feed.start();
    const loop = (now: number) => {
      this.raf = requestAnimationFrame(loop);
      // Redraw about every 0.8 px of scroll: 20 Hz for a 30 s window,
      // 2 Hz for 10 minutes (each pixel column then spans ~1 s), so a
      // long window costs no more than a short one.
      const w = Number.isFinite(this.windowS) && !this.zoom ? this.windowS : 600;
      if (now - this.lastDraw < Math.min(500, Math.max(45, w * 0.8))) return;
      if (this.store.epoch !== this.epochSeen) {
        this.epochSeen = this.store.epoch;
        this.zoom = null;
        this.paused = false;
        this.fetchedFrom = Infinity;
        this.note = null;
        this.snap = null;
        this.epoch++;
      }
      if (this.store.version === this.seen) return;
      this.seen = this.store.version;
      this.lastDraw = now;
      if (!this.paused) {
        this.snap = this.store.last;
        if (!this.zoom) this.range = this.liveRange();
      }
      this.tick++;
    };
    this.raf = requestAnimationFrame(loop);
  }

  stop(): void {
    cancelAnimationFrame(this.raf);
    this.feed.stop();
  }

  liveRange(): [number, number] {
    const sp = this.store.span();
    if (!sp) return [0, 1];
    const end = sp[1];
    const w = this.windowS;
    // A stream younger than the window fills it from the left instead of
    // showing negative times before it began.
    if (Number.isFinite(w) && end - w < 0 && sp[0] >= 0) return [0, w];
    const start = Number.isFinite(w) ? end - w : sp[0];
    return [start, Math.max(end, start + 1)];
  }

  setWindow(s: number): void {
    this.windowS = s;
    this.zoom = null;
    this.range = this.liveRange();
    this.tick++;
  }

  togglePause(): void {
    this.paused = !this.paused;
    if (!this.paused) {
      this.snap = this.store.last;
      this.zoom = null;
      this.range = this.liveRange();
      this.tick++;
    }
  }

  toggleDevice(i: number): void {
    this.hidden = this.hidden.includes(i) ? this.hidden.filter((x) => x !== i) : [...this.hidden, i];
    this.epoch++;
  }

  /** Zoom into [a, b]; older data than held comes from `/history`: one
   *  request per zoom for every chart, never two at once, never again for
   *  a range already asked for. */
  async zoomTo(a: number, b: number): Promise<void> {
    if (!(b > a)) return;
    this.zoom = [a, b];
    this.range = [a, b];
    this.tick++;
    if (this.inflight) await this.inflight;
    const sp = this.store.span();
    if (!sp || a >= sp[0] || a >= this.fetchedFrom) return;
    const to = Math.min(sp[0], this.fetchedFrom);
    const epoch = this.store.epoch;
    this.loading = true;
    this.inflight = (async () => {
      try {
        const h = await fetchHistory(a, to, 3000);
        if (this.store.epoch !== epoch) return;
        this.fetchedFrom = a;
        const n = this.store.prepend(h.snaps);
        for (const e of h.events) this.store.apply(e);
        this.note = n ? null : 'The monitor holds nothing older.';
      } catch (e) {
        this.note = `History request failed: ${(e as Error).message}`;
      } finally {
        this.loading = false;
        this.inflight = null;
        this.tick++;
      }
    })();
    await this.inflight;
  }

  /** Zoom out to twice the shown range, around its middle. */
  zoomOut(): void {
    const [a, b] = this.range;
    const w = b - a;
    void this.zoomTo(a - w / 2, b + w / 2);
  }

  resetZoom(): void {
    this.zoom = null;
    this.note = null;
    this.range = this.liveRange();
    this.tick++;
  }
}
