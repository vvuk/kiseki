// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The monitor's feed for the whole app: one WebSocket to `/monitor/ws`
// and one store of its columns, shared by every monitor panel on every
// tab. Opened when the first monitor panel mounts, closed after the last
// one unmounts (`MonitorHub`), so a tab without monitor panels costs
// nothing.
import { auth } from "../auth.svelte";
import type { Link } from "../socket";
import { Feed, probeFeed, wsUrl, type FeedProblem } from "./feed";
import { Store } from "./store";

export class MonitorSource {
  store = new Store();
  feed: Feed;
  link = $state<Link>("connecting");
  /** Why the feed is not open (`404`: telemetry off; `503`: busy, or the
   *  feed failed until the daemon restarts; `401`: not logged in), asked
   *  after every lost or refused connection; cleared when the feed opens. */
  away = $state<FeedProblem | null>(null);
  /** The feed's socket is running (between `start` and `stop`). */
  running = false;
  /** Probes asked after a lost feed (only the latest's answer is kept). */
  private probes = 0;

  constructor(url = wsUrl()) {
    this.feed = new Feed(
      this.store,
      () => {
        this.link = this.feed.link;
        if (this.link === "open") this.away = null;
      },
      url,
      () => this.lost(),
    );
  }

  /** The feed closed or was refused: the token may be gone (the login
   *  form follows) or the feed off or failed (the panels say so). The
   *  socket's backoff bounds how often this asks. */
  private lost(): void {
    auth.lost();
    // Two probes from two closes may answer out of order: only the
    // latest is shown.
    const seq = ++this.probes;
    void probeFeed().then((p) => {
      if (seq === this.probes && this.feed.link !== "open") this.away = p;
    });
  }

  start(): void {
    if (this.running) return;
    this.running = true;
    this.feed.start();
  }

  stop(): void {
    if (!this.running) return;
    this.running = false;
    this.feed.stop();
  }
}
