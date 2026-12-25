// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// What every monitor panel reads of its tab's view, derived once per
// panel: the stream's hello (changes only with a new stream), the shown
// snapshot (frozen while paused), the devices shown, the theme's colours
// and the feed's state in words.
import { getContext, onDestroy, setContext } from "svelte";
import type { App } from "../../shell/app.svelte";
import { useTab } from "../../panels/tab-context";
import { cssVar, theme } from "../../theme.svelte";
import { hubFor, type MonitorHub } from "../hub.svelte";
import { col } from "../store";
import type { MonitorView } from "../view.svelte";
// Every monitor panel imports this module, so the shared look comes with
// the first one (its own CSS chunk).
import "./monitor.css";

export type Tone = "ok" | "warn" | "fault" | "muted";

const HUB = Symbol("kiseki.monitor-hub");

/** Tests give their own hub (a fake feed). */
export function provideHub(h: MonitorHub): void {
  setContext(HUB, h);
}
export function hubContext(h: MonitorHub): [symbol, MonitorHub] {
  return [HUB, h];
}

/** The view of this panel's tab, for as long as the panel is mounted
 *  (call during component init). */
export function useMonitor(app: App, controls = false): { view: MonitorView; tab: string } {
  const tab = useTab();
  const hub = getContext<MonitorHub | undefined>(HUB) ?? hubFor(app);
  const u = hub.use(tab, controls);
  onDestroy(u.release);
  return { view: u.view, tab };
}

export class Bits {
  constructor(readonly view: MonitorView) {}

  hello = $derived.by(() => {
    void this.view.epoch;
    return this.view.store.hello;
  });
  last = $derived.by(() => {
    void this.view.tick;
    return this.view.snap;
  });
  devs = $derived((this.hello?.devices ?? []).map((d, i) => ({ d, i })));
  shown = $derived(this.devs.filter((x) => !this.view.hidden.includes(x.i)));
  /** The shown devices with motors: only these have a motion queue. */
  movers = $derived(this.shown.filter(({ d }) => d.motors.length > 0));
  /** Colours are read from the theme: they follow its version. */
  c = $derived.by(() => {
    void theme.version;
    return {
      warn: cssVar("--warn"),
      fault: cssVar("--fault"),
      ok: cssVar("--ok"),
      text2: cssVar("--text-2"),
      text3: cssVar("--text-3"),
    };
  });

  toneColor(t: Tone): string {
    const c = this.c;
    return t === "fault"
      ? c.fault
      : t === "warn"
        ? c.warn
        : t === "ok"
          ? c.ok
          : c.text3;
  }

  /** The feed in a word and a sentence. */
  conn = $derived.by((): { label: string; tone: Tone; detail: string } => {
    const v = this.view;
    void v.tick;
    const m = v.store.monitor;
    if (v.link === "closed")
      return {
        label: "closed",
        tone: "muted",
        detail: "The page closed the monitor feed",
      };
    if (v.link === "connecting")
      return {
        label: "connecting",
        tone: "muted",
        detail: "Opening the monitor feed",
      };
    if (v.link === "reconnecting")
      return {
        label: v.away?.status === 404 ? "telemetry off" : "monitor away",
        tone: "warn",
        detail:
          v.away?.message ??
          `The monitor is not reachable; retrying (attempt ${v.feed.attempt})`,
      };
    if (m?.mode === "replay")
      return {
        label: m.ended ? "replay ended" : "replay",
        tone: "muted",
        detail: m.status,
      };
    if (m && !m.status.startsWith("connected"))
      return { label: "host away", tone: "warn", detail: m.status };
    if (v.store.phase === "backlog")
      return {
        label: "loading",
        tone: "muted",
        detail: "Receiving the backlog",
      };
    return { label: "live", tone: "ok", detail: m?.status ?? "connected" };
  });

  /** Queue tone: below the guarantee is a fault, within 1.2x of it a warning. */
  queueTone(q: number | null | undefined): Tone {
    const h = this.hello;
    if (q == null || !h) return "muted";
    const g = h.min_queue_time_s;
    return q < g ? "fault" : q < g * 1.2 ? "warn" : "ok";
  }

  /** The least queued time in the last 10 s of the shown range. */
  recentLeast(i: number): number | null {
    void this.view.tick;
    const st = this.view.store;
    const q = st.cols.get(col.dev(i, "qmin"));
    if (!q || !st.t.length) return null;
    const t1 = Math.min(this.view.range[1], st.t[st.t.length - 1]);
    let lo: number | null = null;
    for (let j = st.t.length - 1; j >= 0 && st.t[j] >= t1 - 10; j--) {
      if (st.t[j] > t1) continue;
      const v = q[j];
      if (v != null && (lo === null || v < lo)) lo = v;
    }
    return lo;
  }

  /** Latest of a store column (1 s rates). */
  latest(id: string): number | null {
    void this.view.tick;
    const cc = this.view.store.cols.get(id);
    if (!cc) return null;
    for (let j = cc.length - 1; j >= Math.max(0, cc.length - 40); j--)
      if (cc[j] != null) return cc[j];
    return null;
  }
}
