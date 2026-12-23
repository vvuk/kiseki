// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Input shaper panel against `resonance.last` answers recorded from
// `--sim` daemons (calibration/resonance-recorded.json): the shaper in
// force with its units, the suggested candidate, the cleared, failed and
// empty states, when it reads (mount, a new connection, a config reload,
// a resonance command ending), and the link to the Calibrate tab.
import { afterEach, describe, expect, it, vi } from "vitest";
import { flushSync, mount, unmount } from "svelte";

// uPlot draws on a canvas jsdom does not have: record what it is given.
const plots = vi.hoisted(
  () =>
    [] as {
      opts: { height: number; series: { label?: string }[] };
      data: (number | null)[][];
    }[],
);
vi.mock("uplot", () => ({
  default: class {
    constructor(opts: never, data: never) {
      plots.push({ opts, data });
    }
    destroy() {}
    setSize() {}
  },
}));

import { ALL, serve, tick } from "../../api/objects-testkit";
import type { ObjectValue, ResonanceLastResult } from "../../api/types";
import type { Want } from "../../api/objects";
import { CAPS_ALL, FakeSocket } from "../../calibration/testkit";
import recorded from "../../calibration/resonance-recorded.json";
import { openApp } from "../../shell/app-testkit";
import ShaperPanel from "./ShaperPanel.svelte";

/** The want the registry entry gives this type. */
const WANT: Want = {
  shaper: null,
  daemon: ["queue_running"],
  capabilities: ["resonance_x", "resonance_y"],
};
const LAST = (k: string) =>
  (recorded.exchanges as Record<string, { response: { result?: unknown } }>)[k]
    .response.result as ResonanceLastResult;

const mounted: (() => void)[] = [];
afterEach(() => {
  for (const f of mounted.splice(0)) f();
  document.body.innerHTML = "";
  plots.length = 0;
});

async function rig(
  over: Record<string, ObjectValue | null> = {},
  view: "basic" | "advanced" = "basic",
  pxH = 540,
) {
  const s = new FakeSocket();
  const app = openApp(s);
  const detach = app.attach({}, WANT);
  await serve(s, {
    capabilities: CAPS_ALL as never,
    ...over,
  } as Record<string, ObjectValue>);
  const target = document.createElement("div");
  document.body.appendChild(target);
  const options: Record<string, unknown>[] = [];
  const props = $state({ options: {} as Record<string, unknown> });
  const c = mount(ShaperPanel, {
    target,
    props: {
      app,
      get objs() {
        return app.objs.narrow(WANT);
      },
      view,
      get options() {
        return props.options;
      },
      setOptions: (o: Record<string, unknown>) => {
        options.push(o);
        props.options = o;
      },
      size: { w: 6, h: Math.round(pxH / 90), px: { w: 560, h: pxH } },
    },
  });
  mounted.push(() => {
    void unmount(c);
    detach();
    app.stop();
  });
  flushSync();
  const q = (id: string) =>
    target.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  return {
    s,
    app,
    target,
    q,
    options,
    text: (id: string) => q(id)?.textContent?.replace(/\s+/g, " ").trim() ?? "",
    reads: () => s.of("resonance.last").length,
    async answer(r: unknown) {
      s.answer("resonance.last", r);
      await tick();
      flushSync();
    },
    async flush() {
      await tick();
      flushSync();
    },
  };
}

describe("the shaper in force", () => {
  it('per axis with its type and frequency in Hz; "none" for no shaper', async () => {
    const p = await rig({
      shaper: {
        x: { type: "mzv", frequency: 52.5, damping: 0.1 },
        y: { type: "none", frequency: null, damping: null },
      } as never,
    });
    expect(p.text("force-x")).toBe("MZV · 52.5 Hz");
    expect(p.q("force-x")!.title).toBe("damping 0.100");
    expect(p.text("force-y")).toBe("none");
  });

  it('a null type (no machine) is a dash, not "none"; damping in the advanced view', async () => {
    const p = await rig(
      {
        shaper: {
          x: { type: null, frequency: null, damping: null },
          y: { type: "zv", frequency: 40, damping: 0.08 },
        } as never,
      },
      "advanced",
    );
    expect(p.text("force-x")).toBe("–");
    expect(p.q("force-x")!.title).toBe("No machine up");
    expect(p.text("force-y")).toBe("ZV · 40.0 Hz · damping 0.080");
  });

  it("the shaper object absent: dashes", async () => {
    const p = await rig({ shaper: null });
    expect(p.text("force-x")).toBe("–");
  });
});

describe("the last measurement", () => {
  // Fix round of stage 3, finding 7: a basic panel too short for the
  // plot with its axis shows none (never a squashed plot).
  it("a basic panel too short for the plot says so instead of squashing it", async () => {
    const p = await rig({}, "basic", 420);
    await p.answer(LAST("last-after-x"));
    expect(p.q("shaper-plot")).toBeNull();
    expect(p.q("shaper-noplot")).not.toBeNull();
    const q = await rig({}, "advanced", 420);
    await q.answer(LAST("last-after-x"));
    expect(q.q("shaper-plot")).not.toBeNull();
  });

  it("reads resonance.last once on mount and shows the recorded result: when, the plot, the suggested candidate", async () => {
    const p = await rig();
    expect(p.reads()).toBe(1);
    expect(p.s.last("resonance.last").params).toEqual({});
    expect(p.text("last-x")).toMatch(/^X: reading/);
    await p.answer(LAST("last-after-x"));
    expect(p.text("last-x")).toBe(
      "X: measured 1:38 after the daemon started (the daemon's clock), 20 to 70 Hz.",
    );
    expect(p.text("last-y")).toBe(
      "Y: no measurement since the daemon started (results are kept while the machine is up, not saved).",
    );
    expect(p.text("sugg-x")).toBe(
      "Suggested ZV · 48.0 Hz <1 % left · passes · 10.5 ms",
    );
    expect(p.q("shaper-plot")).not.toBeNull();
    expect(plots.at(-1)!.opts.series.map((s) => s.label)).toContain(
      "after zv (suggested)",
    );
    // One axis has a result: no switch.
    expect(p.q("axis-x")).toBeNull();
    expect(p.reads()).toBe(1);
  });

  it("the advanced view lists every candidate with the suggested one marked", async () => {
    const p = await rig({}, "advanced");
    await p.answer(LAST("last-after-x"));
    const rows = [...p.q("cands-x")!.querySelectorAll("tbody tr")].map((r) =>
      [...r.children].map((c) => c.textContent!.trim()),
    );
    expect(rows).toEqual([
      ["ZV ★", "48.0", "<1 %", "7 %", "yes", "10.5 ms"],
      ["MZV", "47.8", "<1 %", "4 %", "yes", "15.7 ms"],
      ["ZVD", "48.0", "<1 %", "<1 %", "yes", "20.9 ms"],
    ]);
    expect(p.q("cands-y")).toBeNull();
  });

  it("switches the plotted axis when both have a result (stored in the options)", async () => {
    const x = LAST("last-after-x");
    const yr = { ...x.x.result!, axis: "y", suggested: 1 };
    const p = await rig();
    await p.answer({ x: x.x, y: { result: yr, error: null, cleared: false } });
    expect(p.text("sugg-x")).toMatch(/^Suggested ZV/);
    p.q("axis-y")!.click();
    flushSync();
    expect(p.options.at(-1)).toEqual({ axis: "y" });
    expect(p.text("sugg-y")).toMatch(/^Suggested MZV · 47.8 Hz/);
    expect(p.q("axis-y")!.getAttribute("aria-checked")).toBe("true");
  });

  it("a failed latest run shows its error, and an earlier result still held", async () => {
    const p = await rig();
    await p.answer(LAST("last-after-refused"));
    expect(p.text("last-x")).toBe(
      "X: the latest run gave no result: resonance measurement: there is a peak at about 47 Hz, but the sweep starts too close to it, at 44 Hz, to pin the resonance down: measure from a lower frequency, best from 5 Hz",
    );
    expect(p.text("older-x")).toBe(
      "An earlier result is still held, measured 1:38 after the daemon started.",
    );
    expect(p.q("shaper-plot")).not.toBeNull();
    expect(p.text("last-y")).toMatch(
      /^Y: the latest run gave no result: resonance measurement: aborted/,
    );
  });

  it("cleared by a reload or reconnect, and nothing measured", async () => {
    const p = await rig();
    await p.answer(LAST("last-cleared"));
    expect(p.text("last-x")).toBe(
      "X: the measurement was cleared by a config reload or a reconnect: measure again.",
    );
    expect(p.q("shaper-plot")).toBeNull();
    const q = await rig();
    await q.answer(LAST("last-empty"));
    expect(q.text("last-x")).toMatch(
      /^X: no measurement since the daemon started/,
    );
    expect(q.q("shaper-plot")).toBeNull();
  });

  it("a refused read is shown, not invented", async () => {
    const p = await rig();
    p.s.refuse("resonance.last", "refused", "no machine");
    await p.flush();
    expect(p.text("last-x")).toBe(
      "X: the last measurement could not be read: no machine",
    );
  });

  it("reads again on a new connection and when a resonance command stops running", async () => {
    const p = await rig();
    await p.answer(LAST("last-after-x"));
    expect(p.reads()).toBe(1);
    const D = ALL.daemon as Record<string, unknown>;
    let seq = 3000;
    const delta = (running: string | null) => ({
      topic: "objects",
      data: {
        seq: ++seq,
        generation: p.app.objs.generation,
        changed: { daemon: { ...D, queue_running: running } },
        added: [],
        removed: [],
      },
    });
    p.s.push(delta("resonance.measure"));
    await p.flush();
    expect(p.reads()).toBe(1);
    p.s.push(delta(null));
    await p.flush();
    expect(p.reads()).toBe(2);
    await p.answer(LAST("last-after-x"));
    // A new connection: the old answer is dropped and read again.
    p.app.hello = { ...p.app.hello!, instance: "other" };
    await p.flush();
    expect(p.reads()).toBe(3);
    expect(p.q("shaper-plot")).toBeNull();
  });
});

it("links to the Calibrate tab resonance section", async () => {
  const p = await rig();
  const a = p.q("open-calibration") as HTMLAnchorElement;
  expect(a.tagName).toBe("A");
  expect(a.getAttribute("href")).toBe("#/calibration?section=resonance");
});

describe("what the config allows (capabilities)", () => {
  const NO_X = {
    available: false,
    reason: 'no accelerometer measures X: name one in resonance-test',
  };

  it("says why an axis cannot be measured, the other axis as before", async () => {
    const p = await rig({
      capabilities: { ...CAPS_ALL, resonance_x: NO_X } as never,
    });
    expect(p.text("last-x")).toBe(`X cannot be measured: ${NO_X.reason}`);
  });

  it("a held result is still shown for an axis that cannot be measured now", async () => {
    const p = await rig({
      capabilities: { ...CAPS_ALL, resonance_x: NO_X } as never,
    });
    await p.answer(LAST("last-after-x"));
    expect(p.text("last-x")).toMatch(/^X: measured/);
  });

  it("without the object, with it null or a field missing: nothing is said", async () => {
    for (const c of [
      null,
      { resonance_x: null, resonance_y: null },
      { resonance_y: CAPS_ALL.resonance_y },
    ]) {
      const p = await rig({ capabilities: c as never });
      expect(p.text("last-x")).not.toMatch(/cannot be measured/);
      expect(p.text("last-x")).toMatch(/^X: /);
    }
  });
});
