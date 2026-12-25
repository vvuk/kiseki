// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom

// The monitor's one feed per app and one time view per tab: the feed
// opens with the first monitor panel and closes after the last; the
// panels of one tab share a view, other tabs have their own; a tab's
// window survives its panels; the keys act on the right view and never
// while typing. The feed's banner logic (`MonitorSource.away`).
import { describe, expect, it, vi } from "vitest";
import type { FeedProblem } from "./feed";

const h = vi.hoisted(() => ({
  feeds: [] as {
    link: string;
    started: number;
    stopped: number;
    onChange: () => void;
    onLost: () => void;
  }[],
  probes: [] as ((p: FeedProblem | null) => void)[],
}));

vi.mock("../auth.svelte", () => ({ auth: { lost: () => {} } }));
vi.mock("./feed", async (orig) => ({
  ...(await orig<typeof import("./feed")>()),
  wsUrl: () => "ws://test/monitor/ws",
  probeFeed: () => new Promise<FeedProblem | null>((r) => h.probes.push(r)),
  Feed: class {
    link = "connecting";
    started = 0;
    stopped = 0;
    constructor(
      _store: unknown,
      onChange: () => void,
      _url: string,
      onLost: () => void,
    ) {
      h.feeds.push(Object.assign(this, { onChange, onLost }));
    }
    start() {
      this.started++;
    }
    stop() {
      this.stopped++;
    }
  },
}));

import { MonitorHub, keyIsFree } from "./hub.svelte";
import { MonitorSource } from "./source.svelte";

const gone: FeedProblem = {
  status: 503,
  message: "the monitor failed (x): restart the daemon to get it back",
};
const busy: FeedProblem = { status: 503, message: "too many" };
const tick = async () => {
  await Promise.resolve();
  await Promise.resolve();
};

function hub() {
  h.feeds.length = 0;
  const win = {
    add: [] as unknown[],
    removed: [] as unknown[],
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  };
  return { hub: new MonitorHub(undefined, win as unknown as Window), win };
}

describe("MonitorHub", () => {
  it("keeps the feed's last monitor record after the feed closes (replay or live)", () => {
    const { hub: m } = hub();
    expect(m.status).toBeNull();
    const a = m.use("monitor");
    const rec = { type: "monitor", mode: "replay", status: "playing", ended: false, session: 1, dropped: 0 } as const;
    m.source!.store.apply(rec);
    expect(m.status).toEqual(rec);
    m.source!.store.apply({ ...rec, ended: true });
    expect(m.status?.ended).toBe(true);
    a.release();
    expect(m.source).toBeNull();
    expect(m.status?.mode).toBe("replay");
  });

  it("opens the one feed with the first panel and closes it after the last", () => {
    const { hub: m, win } = hub();
    expect(h.feeds.length).toBe(0);
    const a = m.use("monitor");
    expect(h.feeds.length).toBe(1);
    expect(h.feeds[0].started).toBe(1);
    expect(win.addEventListener).toHaveBeenCalledTimes(1);
    const b = m.use("monitor");
    const c = m.use("dashboard");
    // Still one feed, started once.
    expect(h.feeds.length).toBe(1);
    expect(h.feeds[0].started).toBe(1);
    expect(m.count).toBe(3);
    a.release();
    b.release();
    expect(h.feeds[0].stopped).toBe(0);
    c.release();
    expect(h.feeds[0].stopped).toBe(1);
    expect(m.source).toBeNull();
    expect(win.removeEventListener).toHaveBeenCalledTimes(1);
    // A release twice counts once.
    c.release();
    expect(m.count).toBe(0);
    // The next panel opens a new feed (the old store is dropped).
    const d = m.use("monitor");
    expect(h.feeds.length).toBe(2);
    expect(h.feeds[1].started).toBe(1);
    d.release();
  });

  it("shares one view per tab; another tab has its own", () => {
    const { hub: m } = hub();
    const a = m.use("monitor");
    const b = m.use("monitor");
    const c = m.use("dashboard");
    expect(a.view).toBe(b.view);
    expect(c.view).not.toBe(a.view);
    expect(a.view.source).toBe(c.view.source);
    // Zoom, window and hidden devices on one panel are the tab's.
    a.view.setWindow(30);
    a.view.toggleDevice(1);
    expect(b.view.windowS).toBe(30);
    expect(b.view.hidden).toEqual([1]);
    expect(c.view.windowS).toBe(120);
    void a.view.zoomTo(10, 20);
    expect(b.view.zoom).toEqual([10, 20]);
    expect(c.view.zoom).toBeNull();
    a.release();
    b.release();
    c.release();
  });

  it("keeps a tab window and hidden devices after its last panel", () => {
    const { hub: m } = hub();
    const keep = m.use("dashboard");
    const a = m.use("monitor");
    a.view.setWindow(600);
    a.view.toggleDevice(0);
    a.release();
    const b = m.use("monitor");
    expect(b.view).not.toBe(a.view);
    expect(b.view.windowS).toBe(600);
    expect(b.view.hidden).toEqual([0]);
    b.release();
    keep.release();
  });
});

describe("the monitor keys", () => {
  const key = (
    k: string,
    target: Element,
    mods: Partial<KeyboardEvent> = {},
  ) => {
    const e = new KeyboardEvent("keydown", {
      key: k,
      bubbles: true,
      cancelable: true,
      ...mods,
    });
    target.dispatchEvent(e);
    return e;
  };

  it("act on the focused panel tab, or the only tab, never while typing", () => {
    h.feeds.length = 0;
    const m = new MonitorHub(undefined, window);
    const u = m.use("monitor");
    const v = u.view;
    const panel = document.createElement("div");
    panel.dataset.monitorTab = "monitor";
    const btn = document.createElement("button");
    const input = document.createElement("input");
    panel.append(btn, input);
    document.body.append(panel);

    // Space pauses only a tab that shows the controls (this one, from
    // here on).
    key(" ", document.body);
    expect(v.paused).toBe(false);
    const ctl = m.use("monitor", true);
    key("1", document.body);
    expect(v.windowS).toBe(30);
    key("3", btn);
    expect(v.windowS).toBe(600);
    key("4", panel);
    expect(v.windowS).toBe(Infinity);
    // Typing in a field: nothing.
    key("2", input);
    expect(v.windowS).toBe(Infinity);
    // Space on a button presses it; with nothing focused it pauses.
    key(" ", btn);
    expect(v.paused).toBe(false);
    const e = key(" ", document.body);
    expect(v.paused).toBe(true);
    expect(e.defaultPrevented).toBe(true);
    key("p", panel);
    expect(v.paused).toBe(false);
    // A modifier: nothing.
    key("2", document.body, { ctrlKey: true });
    expect(v.windowS).toBe(Infinity);
    // Esc after a zoom: back to the live window.
    void v.zoomTo(1, 2);
    key("Escape", document.body);
    expect(v.zoom).toBeNull();
    // A key in another (non-monitor) part of the page with two tabs' views: nothing.
    const other = m.use("dashboard");
    key("1", document.body);
    expect(v.windowS).toBe(Infinity);
    other.release();
    // The controls panel removed while paused: space still resumes, but
    // does not pause again.
    key(" ", document.body);
    expect(v.paused).toBe(true);
    ctl.release();
    key(" ", document.body);
    expect(v.paused).toBe(false);
    key(" ", document.body);
    expect(v.paused).toBe(false);
    key("p", panel);
    expect(v.paused).toBe(false);
    u.release();
    // No panel: the keys are not listened to.
    key("2", document.body);
    expect(v.windowS).toBe(Infinity);
    panel.remove();
  });

  it("keyIsFree: fields, contenteditable, menus, modifiers", () => {
    const ev = (k: string, t: Element, mods: Partial<KeyboardEvent> = {}) => {
      const e = new KeyboardEvent("keydown", { key: k, ...mods });
      Object.defineProperty(e, "target", { value: t });
      return e;
    };
    const div = document.createElement("div");
    expect(keyIsFree(ev("1", div))).toBe(true);
    expect(keyIsFree(ev("1", document.createElement("textarea")))).toBe(false);
    expect(keyIsFree(ev("1", document.createElement("select")))).toBe(false);
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    const item = document.createElement("div");
    menu.append(item);
    expect(keyIsFree(ev("1", item))).toBe(false);
    // A dialog, an alert dialog, a listbox, an armed button (AskButton).
    for (const attr of [["role", "dialog"], ["role", "alertdialog"], ["role", "listbox"], ["data-question", ""]]) {
      const box = document.createElement("div");
      box.setAttribute(attr[0], attr[1]);
      const inner = document.createElement("span");
      box.append(inner);
      expect(keyIsFree(ev("1", inner)), attr.join("=")).toBe(false);
      expect(keyIsFree(ev(" ", inner)), attr.join("=")).toBe(false);
    }
    expect(keyIsFree(ev("1", div, { altKey: true }))).toBe(false);
    expect(keyIsFree(ev("Enter", document.createElement("a")))).toBe(false);
    expect(keyIsFree(ev("-", document.createElement("button")))).toBe(true);
  });

  // Delta review note 9: a popover open with the focus on the body.
  it("keyIsFree: refused while any overlay is open in the page, wherever the focus is", () => {
    const ev = (k: string, t: Element) => {
      const e = new KeyboardEvent("keydown", { key: k });
      Object.defineProperty(e, "target", { value: t });
      return e;
    };
    for (const attr of [["role", "dialog"], ["role", "menu"], ["role", "alertdialog"], ["role", "listbox"], ["data-question", ""]]) {
      const box = document.createElement("div");
      box.setAttribute(attr[0], attr[1]);
      document.body.append(box);
      expect(keyIsFree(ev("p", document.body)), attr.join("=")).toBe(false);
      expect(keyIsFree(ev("3", document.body)), attr.join("=")).toBe(false);
      box.remove();
      expect(keyIsFree(ev("p", document.body)), attr.join("=")).toBe(true);
    }
  });
});

describe("MonitorSource banner", () => {
  it("shows the probe, clears when the feed opens", async () => {
    h.feeds.length = 0;
    h.probes.length = 0;
    const s = new MonitorSource();
    const feed = h.feeds[0];
    feed.onLost();
    h.probes[0](gone);
    await tick();
    expect(s.away).toEqual(gone);
    feed.link = "open";
    feed.onChange();
    expect(s.away).toBeNull();
  });

  it("ignores a probe answering after the feed opened", async () => {
    h.feeds.length = 0;
    h.probes.length = 0;
    const s = new MonitorSource();
    const feed = h.feeds[0];
    feed.onLost();
    feed.link = "open";
    feed.onChange();
    h.probes[0](gone);
    await tick();
    expect(s.away).toBeNull();
  });

  it("takes the latest probe when two answer out of order", async () => {
    h.feeds.length = 0;
    h.probes.length = 0;
    const s = new MonitorSource();
    const feed = h.feeds[0];
    feed.onLost();
    feed.onLost();
    h.probes[1](busy);
    await tick();
    h.probes[0](null);
    await tick();
    expect(s.away).toEqual(busy);
  });
});
