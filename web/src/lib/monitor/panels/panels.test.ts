// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom

// Every monitor panel type, mounted in jsdom over a fake feed: before a
// stream it says why inside the panel (telemetry off, the monitor busy or
// failed, no answer, connecting, waiting for the host; never a blank
// chart), and with a stream it shows its content; the controls drive the
// tab's one view.
import { flushSync, mount, unmount, type Component } from "svelte";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import fixture from "../../telemetry/fixture.json";
import type { Record as TRecord } from "../../telemetry/types";
import type { FeedProblem } from "../feed";

vi.mock("../../auth.svelte", () => ({ auth: { lost: () => {} } }));
vi.mock("../feed", async (orig) => ({
  ...(await orig<typeof import("../feed")>()),
  wsUrl: () => "ws://test/monitor/ws",
  probeFeed: () => new Promise<FeedProblem | null>(() => {}),
  Feed: class {
    link = "connecting";
    attempt = 1;
    start() {}
    stop() {}
  },
}));

import { NO_OBJECTS } from "../../api/objects";
import { PANELS } from "../../panels/registry";
import type { PanelProps } from "../../panels/types";
import { tabContext } from "../../panels/tab-context";
import type { App } from "../../shell/app.svelte";
import { MonitorHub } from "../hub.svelte";
import { MonitorSource } from "../source.svelte";
import { hubContext } from "./bits.svelte";

beforeAll(() => {
  // A canvas that draws nothing (jsdom has none), and what uPlot asks.
  const ctx = new Proxy(
    {},
    {
      get: (_t, k) =>
        k === "measureText"
          ? () => ({ width: 10 })
          : k === "canvas"
            ? document.createElement("canvas")
            : () => {},
      set: () => true,
    },
  );
  HTMLCanvasElement.prototype.getContext = (() =>
    ctx) as unknown as HTMLCanvasElement["getContext"];
  globalThis.Path2D ??= class {
    moveTo() {}
    lineTo() {}
    rect() {}
    arc() {}
    closePath() {}
    bezierCurveTo() {}
    addPath() {}
  } as unknown as typeof Path2D;
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  window.matchMedia ??= ((q: string) => ({
    matches: false,
    media: q,
    addEventListener() {},
    removeEventListener() {},
    addListener() {},
    removeListener() {},
  })) as unknown as typeof window.matchMedia;
});

const types = PANELS.filter((p) => p.ownFeed && p.group === 'diagnostics');
const mounted: (() => void)[] = [];
afterEach(() => {
  while (mounted.length) mounted.pop()!();
});

async function rig(type: string) {
  const def = types.find((t) => t.type === type)!;
  const C = (await def.load!()).default as Component<PanelProps>;
  const src = new MonitorSource();
  const hub = new MonitorHub(() => src, null);
  const target = document.createElement("div");
  document.body.append(target);
  const c = mount(C, {
    target,
    props: {
      app: {} as App,
      objs: NO_OBJECTS,
      view: "basic",
      options: {},
      setOptions: () => {},
      size: { w: 12, h: 4, px: { w: 900, h: 400 } },
    },
    context: new Map<unknown, unknown>([
      hubContext(hub),
      tabContext("monitor"),
    ]),
  });
  mounted.push(() => {
    unmount(c);
    target.remove();
  });
  flushSync();
  const view = hub.use("monitor");
  view.release();
  const v = view.view;
  const feed = (recs: unknown[]) => {
    for (const r of recs) src.store.apply(r as TRecord);
    v.epoch++;
    v.snap = src.store.last;
    v.range = v.liveRange();
    v.tick++;
    flushSync();
  };
  const gate = () =>
    target.querySelector<HTMLElement>('[data-testid="monitor-gate"]');
  return { target, src, hub, v, feed, gate };
}

describe("the monitor panel types", () => {
  it('are registered in Diagnostics, loaded on demand, without "values not live"', () => {
    expect(types.map((t) => t.type)).toEqual([
      "monitor-controls",
      "monitor-health",
      "monitor-queue",
      "monitor-trace",
      "monitor-segments",
      "monitor-motors",
      "monitor-motion",
      "monitor-thermal",
      "monitor-loadcell",
      "monitor-links",
      "monitor-events",
      "monitor-hostcost",
    ]);
    for (const t of types) {
      expect(t.group).toBe("diagnostics");
      expect(t.component).toBeUndefined();
      expect(typeof t.load).toBe("function");
      expect(t.sizes.min.w).toBeLessThanOrEqual(t.sizes.basic.w);
      expect(t.sizes.min.h).toBeLessThanOrEqual(t.sizes.basic.h);
    }
  });

  for (const t of types.filter((t) => t.type !== "monitor-controls")) {
    it(`${t.type}: says why there is no stream, never a blank chart`, async () => {
      const r = await rig(t.type);
      // Connecting.
      expect(r.gate()?.dataset.kind).toBe("connecting");
      expect(r.target.querySelector("canvas")).toBeNull();
      // Telemetry off (404).
      r.src.link = "reconnecting";
      r.src.away = {
        status: 404,
        message:
          "Telemetry is off on this daemon (ks-printer started with --no-telemetry).",
      };
      flushSync();
      expect(r.gate()?.dataset.kind).toBe("off");
      expect(r.gate()?.textContent).toContain("Telemetry off");
      expect(r.gate()?.textContent).toContain("--no-telemetry");
      // Busy or failed (503).
      r.src.away = {
        status: 503,
        message: "the monitor failed: restart the daemon",
      };
      flushSync();
      expect(r.gate()?.dataset.kind).toBe("busy");
      expect(r.gate()?.textContent).toContain("restart the daemon");
      // No answer.
      r.src.away = {
        status: 0,
        message: "The server that served this page does not answer.",
      };
      flushSync();
      expect(r.gate()?.dataset.kind).toBe("gone");
      // Open, no hello yet: waiting for the host.
      r.src.link = "open";
      r.src.away = null;
      r.feed([fixture.monitor]);
      expect(r.gate()?.textContent).toContain("Waiting for the host");
      expect(r.gate()?.textContent).toContain(
        "connected to /run/kiseki-telemetry.sock",
      );
      // A stream: the content, no gate.
      r.feed([fixture.hello, fixture.snap, fixture.event, fixture.backlog_end]);
      expect(r.gate()).toBeNull();
      // The feed lost after a stream: a line, the content stays.
      r.src.link = "reconnecting";
      r.src.away = { status: 503, message: "too many monitor connections" };
      flushSync();
      expect(r.gate()).toBeNull();
      expect(
        r.target.querySelector('[data-testid="monitor-lost"]')?.textContent,
      ).toContain("too many monitor connections");
    });
  }

  it("a stream of an unknown format is refused in the panel", async () => {
    const r = await rig("monitor-queue");
    r.src.link = "open";
    r.feed([{ ...fixture.hello, format: 99 }]);
    expect(r.gate()?.dataset.kind).toBe("format");
  });

  it("load cell: the newest reading, its tare and the approach's marks", async () => {
    const r = await rig("monitor-loadcell");
    r.src.link = "open";
    r.feed([
      fixture.monitor,
      fixture.hello,
      fixture.snap,
      fixture.load_cell,
      { ...fixture.snap, seq: 8, t_s: 2.0 },
    ]);
    expect(r.gate()).toBeNull();
    const text = r.target.textContent ?? "";
    expect(text).toContain("nozzle -1200");
    expect(text).toContain("tare -1180");
    expect(
      r.target.querySelector('[data-testid="lc-marks"]')?.textContent,
    ).toContain("tare -1180");
  });

  it("load cell: a printer without one says so", async () => {
    const r = await rig("monitor-loadcell");
    r.src.link = "open";
    r.feed([fixture.monitor, { ...fixture.hello, load_cells: [] }, fixture.snap]);
    expect(r.target.querySelector('[data-testid="lc-none"]')).not.toBeNull();
  });

  it("health strip: speed first, then the device queues and the links; no heaters", async () => {
    const r = await rig("monitor-health");
    r.src.link = "open";
    r.feed([fixture.monitor, fixture.hello, fixture.snap]);
    const tiles = [
      ...r.target.querySelectorAll<HTMLElement>('[data-testid="health-tile"]'),
    ];
    const h = fixture.hello;
    expect(tiles.map((t) => t.querySelector(".tl")?.textContent)).toEqual([
      "Speed",
      ...h.devices.map((d) => `${d.name} queued`),
      ...h.devices.map((d) => `${d.name} link`),
    ]);
  });

  it("a device without motors has a link but no queue", async () => {
    const hello = {
      ...fixture.hello,
      devices: [
        ...fixture.hello.devices,
        { ...fixture.hello.devices[0], name: "sensorboard", motors: [] },
      ],
    };
    const snap = {
      ...fixture.snap,
      devices: [
        ...fixture.snap.devices,
        { ...fixture.snap.devices[0], queued_s: null, motors: [] },
      ],
    };
    const text = async (type: string) => {
      const r = await rig(type);
      r.src.link = "open";
      r.feed([fixture.monitor, hello, snap]);
      expect(r.gate()).toBeNull();
      return r.target.textContent ?? "";
    };
    for (const t of ["monitor-queue", "monitor-segments", "monitor-motion"])
      expect(await text(t), t).not.toContain("sensorboard");
    const health = await text("monitor-health");
    expect(health).not.toContain("sensorboard queued");
    expect(health).toContain("sensorboard link");
    expect(await text("monitor-links")).toContain("sensorboard");
  });

  it("events: newest first; one selected zooms the tab to ±15 s around it", async () => {
    const r = await rig("monitor-events");
    r.src.link = "open";
    r.feed([
      fixture.hello,
      fixture.snap,
      { ...fixture.event, t_s: 40, message: "later" },
      { ...fixture.event, t_s: 10, message: "earlier" },
    ]);
    const evs = [...r.target.querySelectorAll<HTMLButtonElement>("button.ev")];
    expect(evs.map((e) => e.querySelector(".msg")?.textContent)).toEqual([
      "later",
      "earlier",
    ]);
    evs[0].click();
    expect(r.v.zoom).toEqual([25, 55]);
    evs[1].click();
    expect(r.v.zoom).toEqual([-5, 25]);
  });
});

describe("monitor controls", () => {
  it("say the feed state and drive the tab view", async () => {
    const r = await rig("monitor-controls");
    const conn = () =>
      r.target
        .querySelector('[data-testid="monitor-conn"]')
        ?.textContent?.trim();
    expect(conn()).toBe("connecting");
    r.src.link = "reconnecting";
    r.src.away = { status: 404, message: "Telemetry is off." };
    flushSync();
    expect(conn()).toBe("telemetry off");
    r.src.link = "open";
    r.src.away = null;
    r.feed([fixture.monitor, fixture.hello, fixture.snap, fixture.backlog_end]);
    expect(conn()).toBe("live");
    // The machine's state: a replay's only (live, the top bar has it).
    const state = () => r.target.querySelector('[data-testid="monitor-state"]');
    expect(state()).toBeNull();
    r.feed([
      {
        ...fixture.monitor,
        mode: "replay",
        ended: true,
        status: "replay ended",
      },
    ]);
    expect(conn()).toBe("replay ended");
    expect(state()).not.toBeNull();
    const wins = [
      ...r.target.querySelectorAll<HTMLButtonElement>(
        '[data-testid="monitor-window"]',
      ),
    ];
    expect(wins.map((b) => b.textContent)).toEqual([
      "30 s",
      "2 min",
      "10 min",
      "All",
    ]);
    wins[0].click();
    flushSync();
    expect(r.v.windowS).toBe(30);
    expect(wins[0].getAttribute("aria-pressed")).toBe("true");
    r.target
      .querySelector<HTMLButtonElement>('[data-testid="monitor-pause"]')!
      .click();
    flushSync();
    expect(r.v.paused).toBe(true);
    // A device hidden here is hidden on every panel of the tab.
    const dev = r.target.querySelector<HTMLButtonElement>("button.dev")!;
    dev.click();
    flushSync();
    expect(r.v.hidden).toEqual([0]);
    expect(dev.getAttribute("aria-pressed")).toBe("false");
  });
});

// Fix round of stage 3, finding 2: without the "Monitor controls" panel a
// stray space froze every panel with nothing on screen saying so.
describe("the view's state in every monitor panel", () => {
  it("each panel shows paused, zoomed and hidden devices, each with its undo", async () => {
    for (const t of types.filter((x) => x.type !== "monitor-controls")) {
      const r = await rig(t.type);
      r.src.link = "open";
      r.feed([fixture.monitor, fixture.hello, fixture.snap, fixture.backlog_end]);
      const q = (id: string) =>
        r.target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
      expect(q("monitor-viewchip"), t.type).toBeNull();
      r.v.togglePause();
      void r.v.zoomTo(1, 2);
      r.v.toggleDevice(0);
      flushSync();
      expect(q("viewchip-paused")?.textContent, t.type).toMatch(/Paused/);
      expect(q("viewchip-zoomed")?.textContent, t.type).toMatch(/Zoomed/);
      expect(q("viewchip-hidden")?.textContent, t.type).toMatch(/1 device hidden/);
      q("viewchip-resume")!.click();
      flushSync();
      expect(r.v.paused).toBe(false);
      void r.v.zoomTo(1, 2);
      flushSync();
      q("viewchip-reset")!.click();
      flushSync();
      expect(r.v.zoom).toBeNull();
      q("viewchip-show")!.click();
      flushSync();
      expect(r.v.hidden).toEqual([]);
      expect(q("monitor-viewchip"), t.type).toBeNull();
    }
  });
});

// Finding 5: the header drops whole items when narrow; Queue health's
// per-device figures are also in the body.
describe("queue health figures", () => {
  it("are in the panel body for every device shown", async () => {
    const r = await rig("monitor-queue");
    r.src.link = "open";
    r.feed([fixture.monitor, fixture.hello, fixture.snap, fixture.backlog_end]);
    const f = r.target.querySelector<HTMLElement>('[data-testid="queue-figures"]')!;
    for (const d of fixture.hello.devices) expect(f.textContent).toContain(d.name);
    expect(f.querySelectorAll(".pair-group")).toHaveLength(fixture.hello.devices.length);
    expect(f.textContent).toMatch(/below .* for/);
  });
});
