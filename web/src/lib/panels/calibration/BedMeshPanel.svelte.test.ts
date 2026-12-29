// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// @vitest-environment jsdom
// The Bed mesh panel on the app's connection over a fake socket: the map's
// orientation (first row at the bottom, the cell at min X, min Y carrying
// z[0][0]), the figures with sign and unit, hover and keyboard focus, the
// empty states, and the asking actions: arming sends nothing, the
// question's act sends exactly one `gcode.run` with exactly its line,
// once; disabled with the reason while printing, unhomed and not live.
import { afterEach, describe, expect, it } from "vitest";
import { flushSync, mount, unmount } from "svelte";
import { ALL, delta, serve, tick } from "../../api/objects-testkit";
import type { MeshState, ObjectValue } from "../../api/types";
import type { Want } from "../../api/objects";
import { askGuard } from "../../control/ask.svelte";
import { FakeSocket } from "../../calibration/testkit";
import { CALIBRATION_WANT } from "../../calibration/tools";
import { panelDef } from "../registry";
import { openApp } from "../../shell/app-testkit";
import BedMeshPanel from "./BedMeshPanel.svelte";

askGuard.ms = 0;

/** The want the registry entry gives this type. */
const WANT: Want = {
  daemon: ["summary", "queue_running"],
  mesh: null,
  toolhead: ["homed"],
  machine: ["state", "mesh_correction"],
  capabilities: null,
};

const mounted: (() => void)[] = [];
afterEach(() => {
  for (const f of mounted.splice(0)) f();
  document.body.innerHTML = "";
});

async function rig(
  over: Record<string, ObjectValue | null> = {},
  view: "basic" | "advanced" = "basic",
  serveIt = true,
) {
  const s = new FakeSocket();
  const app = openApp(s);
  const detach = app.attach({}, WANT);
  if (serveIt) {
    const objs: Record<string, ObjectValue> = {};
    const drop: string[] = [];
    for (const [k, v] of Object.entries(over))
      if (v === null) drop.push(k);
      else objs[k] = v;
    await serve(s, objs);
    if (drop.length)
      app.store.onDelta({
        seq: 99,
        generation: app.objs.generation ?? 0,
        changed: {},
        added: [],
        removed: drop,
      });
  }
  const target = document.createElement("div");
  document.body.appendChild(target);
  const c = mount(BedMeshPanel, {
    target,
    props: {
      app,
      get objs() {
        return app.objs.narrow(WANT);
      },
      view,
      options: {},
      setOptions: () => {},
      size: { w: 6, h: 5, px: { w: 560, h: 400 } },
    },
  });
  mounted.push(() => {
    void unmount(c);
    detach();
    app.stop();
  });
  flushSync();
  const q = <T extends HTMLElement = HTMLElement>(id: string) =>
    target.querySelector<T>(`[data-testid="${id}"]`);
  return {
    s,
    app,
    target,
    q,
    text: (id: string) => q(id)?.textContent?.trim() ?? "",
    actions: () =>
      s.sent
        .filter(
          (r) =>
            !["objects.list", "objects.subscribe", "subscribe"].includes(
              r.method,
            ),
        )
        .map(({ method, params }) => ({ method, params })),
    click(el: Element | null) {
      if (!el) throw new Error("no such element");
      (el as HTMLElement).click();
      flushSync();
    },
    async flush() {
      await tick();
      flushSync();
    },
  };
}

const MESH: MeshState = {
  min: [10, 20],
  max: [210, 120],
  count: [3, 2],
  z: [
    [-0.08, 0.0, 0.05],
    [0.02, 0.1, -0.03],
  ],
  reference: [110, 70],
  shift: 0.012,
  fade: [1, 10],
  stats: {
    min: -0.08,
    max: 0.1,
    range: 0.18,
    rms_from_plane: 0.041,
    mean: 0.01,
  },
  active: true,
  text: [],
};
const D = ALL.daemon as Record<string, unknown>;
const daemon = (summary: string) =>
  ({ ...D, summary, queue_running: null, queue_pending: 0 }) as never;
const homedAll = {
  ...(ALL.toolhead as object),
  homed: { x: true, y: true, z: true },
} as never;
const can = { available: true, reason: null };
const caps = (over: Record<string, unknown> = {}) =>
  ({
    probe: can,
    bed_mesh: can,
    z_tilt: can,
    eddy_calibration: can,
    resonance_x: can,
    resonance_y: can,
    ...over,
  }) as never;
const idle = {
  capabilities: caps(),
  daemon: daemon("idle"),
  toolhead: homedAll,
  mesh: { mesh: MESH, age_s: 0 } as never,
};

describe("the height map", () => {
  it("draws the first row (min Y) at the bottom; the cell at min X, min Y carries z[0][0]", async () => {
    const p = await rig(idle);
    const rows = [...p.target.querySelectorAll('[role="row"]')];
    expect(rows).toHaveLength(2);
    const top = [...rows[0].querySelectorAll<HTMLElement>('[role="gridcell"]')];
    const bottom = [
      ...rows[1].querySelectorAll<HTMLElement>('[role="gridcell"]'),
    ];
    expect(top.map((c) => Number(c.dataset.z))).toEqual([0.02, 0.1, -0.03]);
    expect(bottom.map((c) => Number(c.dataset.z))).toEqual([-0.08, 0, 0.05]);
    expect(bottom[0].getAttribute("aria-label")).toBe("X 10, Y 20: −0.080 mm");
    expect(top[2].getAttribute("aria-label")).toBe("X 210, Y 120: −0.030 mm");
    expect(top[1].getAttribute("aria-label")).toBe("X 110, Y 120: +0.100 mm");
    // Each cell's number has the other ink as its halo.
    for (const c of [...top, ...bottom])
      expect(c.style.getPropertyValue("--halo")).not.toBe(c.style.color);
    // The axis labels say which way is which.
    expect(p.target.querySelector(".ylab")!.textContent).toMatch(
      /^Y 120\s*Y 20$/,
    );
    expect(p.target.querySelector(".xlab")!.textContent).toMatch(
      /^X 10\s*X 210 mm$/,
    );
    expect(p.q("mesh-grid")!.getAttribute("aria-label")).toContain(
      "Y from 20 mm at the bottom to 120 mm at the top",
    );
  });

  it("shows the figures with sign and unit, and the legend symmetric around 0", async () => {
    const p = await rig(idle);
    expect(p.text("mesh-range")).toBe("0.180mm");
    expect(p.text("mesh-highest")).toBe("+0.100 mm");
    expect(p.text("mesh-lowest")).toBe("−0.080 mm");
    expect(p.text("mesh-points")).toBe("3 × 2");
    expect(p.text("mesh-fade")).toBe("Z 1 to 10 mm");
    expect(p.text("legend-min")).toBe("−0.100");
    expect(p.text("legend-max")).toBe("+0.100");
    expect(p.text("mesh-active")).toContain("In force");
    expect(p.q("mesh-mean")).toBeNull();
    const a = await rig(idle, "advanced");
    expect(a.text("mesh-mean")).toBe("+0.010 mm");
    expect(a.text("mesh-rms")).toBe("0.041 mm");
  });

  it("says a held mesh is not in force", async () => {
    const p = await rig({
      ...idle,
      mesh: { mesh: { ...MESH, active: false }, age_s: 0 } as never,
    });
    expect(p.text("mesh-active")).toMatch(
      /Held, not in force\s+An axis is not homed/,
    );
  });

  it("draws a mesh of many points without gaps between the cells", async () => {
    const p = await rig(idle);
    expect(p.q("mesh-grid")!.classList.contains("dense")).toBe(false);
    const z = Array.from({ length: 2 }, () => Array<number>(100).fill(0.01));
    const big = await rig({
      ...idle,
      mesh: { mesh: { ...MESH, count: [100, 2], z }, age_s: 0 } as never,
    });
    expect(big.q("mesh-grid")!.classList.contains("dense")).toBe(true);
    expect(big.target.querySelectorAll('[role="gridcell"]').length).toBe(200);
  });

  it("shows the value under the pointer and under the keyboard focus", async () => {
    const p = await rig(idle);
    const cells = [
      ...p.target.querySelectorAll<HTMLElement>('[role="gridcell"]'),
    ];
    // One tab stop: the top-left cell (max Y, min X).
    expect(
      cells
        .filter((c) => c.tabIndex === 0)
        .map((c) => [c.dataset.i, c.dataset.j]),
    ).toEqual([["0", "1"]]);
    cells[4].dispatchEvent(new MouseEvent("mouseenter"));
    flushSync();
    expect(p.text("mesh-readout")).toBe("X 110, Y 20: 0.000 mm");
    p.q("mesh-grid")!.dispatchEvent(new MouseEvent("mouseleave"));
    flushSync();
    expect(p.text("mesh-readout")).toMatch(/^Seen from above/);
    cells[0].focus();
    flushSync();
    expect(p.text("mesh-readout")).toBe("X 10, Y 120: +0.020 mm");
    // Down moves toward min Y (drawn below), right toward max X.
    cells[0].dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
    );
    flushSync();
    expect(document.activeElement).toBe(cells[3]);
    expect(p.text("mesh-readout")).toBe("X 10, Y 20: −0.080 mm");
    cells[3].dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }),
    );
    flushSync();
    expect(p.text("mesh-readout")).toBe("X 110, Y 20: 0.000 mm");
    expect(cells.filter((c) => c.tabIndex === 0)).toEqual([cells[4]]);
    cells[4].dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true }),
    );
    flushSync();
    expect(p.text("mesh-readout")).toBe("X 110, Y 120: +0.100 mm");
  });

  it("the points table: rows by Y from the top, signed, 3 decimals", async () => {
    const p = await rig(idle, "advanced");
    const rows = [...p.q("mesh-table")!.querySelectorAll("tbody tr")].map((r) =>
      [...r.children].map((c) => c.textContent!.trim()).join(" "),
    );
    expect(rows).toEqual([
      "120 +0.020 +0.100 −0.030",
      "20 −0.080 0.000 +0.050",
    ]);
    expect(p.text("corr-mesh")).toBe("+0.050 mm");
    expect(p.text("corr-motor")).toBe("0.550 mm");
  });
});

describe("the empty states", () => {
  it("no mesh held", async () => {
    const p = await rig({ ...idle, mesh: { mesh: null, age_s: 0 } as never });
    expect(p.text("mesh-none")).toMatch(/^No bed mesh held/);
    expect(p.text("mesh-none")).toContain("Measure mesh probes the bed");
    expect(p.q("mesh-grid")).toBeNull();
    expect(p.q<HTMLButtonElement>("mesh-measure")!.disabled).toBe(false);
  });

  it("the mesh object absent; before any snapshot nothing acts (state not live)", async () => {
    const p = await rig({ ...idle, mesh: null });
    expect(p.text("mesh-absent")).toMatch(/not served yet/);
    const q = await rig({}, "advanced", false);
    expect(q.text("mesh-absent")).toMatch(/State not live/);
    for (const id of ["mesh-measure", "mesh-tilt", "mesh-clear"])
      expect(q.q<HTMLButtonElement>(id)!.disabled).toBe(true);
    expect(q.text("mesh-lock")).toMatch(/^Measure and level: State not live/);
    expect(q.q("mesh-measure")!.getAttribute("aria-describedby")).toBe(
      q.q("mesh-lock")!.id,
    );
    expect(q.q("mesh-correction")!.textContent).toContain(
      "No correction applied now",
    );
  });
});

describe("what the config allows (capabilities)", () => {
  const NO_TILT = {
    available: false,
    reason: "no `z-tilt` in the printer config",
  };
  const NO_MESH = { available: false, reason: "no `bed-mesh` in the config" };

  it("disables Level Z with the daemon's reason, Measure stays", async () => {
    const p = await rig({ ...idle, capabilities: caps({ z_tilt: NO_TILT }) });
    const t = p.q<HTMLButtonElement>("mesh-tilt")!;
    expect(t.disabled).toBe(true);
    expect(t.title).toBe(NO_TILT.reason);
    expect(p.target.textContent).not.toContain(NO_TILT.reason);
    expect(p.q<HTMLButtonElement>("mesh-measure")!.disabled).toBe(false);
    p.click(t);
    expect(p.q("mesh-ask-tilt")).toBeNull();
    expect(p.actions()).toEqual([]);
  });

  const NO_GANTRY = {
    available: false,
    reason: "no `quad-gantry-level` in the printer config",
  };

  it("a quad gantry: Level Z asks about the gantry and sends its command", async () => {
    const p = await rig({
      ...idle,
      capabilities: caps({ z_tilt: NO_TILT, quad_gantry_level: can }),
    });
    p.click(p.q("mesh-tilt"));
    expect(p.text("mesh-ask-tilt-text")).toMatch(/level the gantry/);
    p.click(p.q("mesh-ask-tilt-yes"));
    expect(p.actions()).toEqual([
      { method: "gcode.run", params: { line: "QUAD_GANTRY_LEVEL" } },
    ]);
  });

  it("only z-tilt: Level Z sends Z_TILT_ADJUST", async () => {
    const p = await rig({
      ...idle,
      capabilities: caps({ quad_gantry_level: NO_GANTRY }),
    });
    p.click(p.q("mesh-tilt"));
    expect(p.text("mesh-ask-tilt-text")).toMatch(/level the bed/);
    p.click(p.q("mesh-ask-tilt-yes"));
    expect(p.actions()).toEqual([
      { method: "gcode.run", params: { line: "Z_TILT_ADJUST" } },
    ]);
  });

  it("neither: one reason that names both", async () => {
    const p = await rig({
      ...idle,
      capabilities: caps({ z_tilt: NO_TILT, quad_gantry_level: NO_GANTRY }),
    });
    expect(p.q<HTMLButtonElement>("mesh-tilt")!.disabled).toBe(true);
    expect(p.q("mesh-tilt")!.title).toBe(
      "no `z-tilt` or `quad-gantry-level` in the printer config",
    );
  });

  it("no want names a capability an older daemon would refuse", () => {
    expect(panelDef("bedmesh")!.want).toMatchObject({ capabilities: null });
    expect(CALIBRATION_WANT.capabilities).toBeNull();
  });

  it("disables Measure with the reason, Level Z stays", async () => {
    const p = await rig({ ...idle, capabilities: caps({ bed_mesh: NO_MESH }) });
    expect(p.q<HTMLButtonElement>("mesh-measure")!.disabled).toBe(true);
    expect(p.q("mesh-measure")!.title).toBe(NO_MESH.reason);
    expect(p.q<HTMLButtonElement>("mesh-tilt")!.disabled).toBe(false);
  });

  it("withdraws an open question when the config stops allowing it", async () => {
    const p = await rig(idle);
    p.click(p.q("mesh-tilt"));
    expect(p.q("mesh-ask-tilt")).not.toBeNull();
    p.s.push(delta({ capabilities: { z_tilt: NO_TILT } }));
    await p.flush();
    expect(p.q("mesh-ask-tilt")).toBeNull();
  });

  it("withdraws the Level Z question when the config levels by the other command", async () => {
    const p = await rig({
      ...idle,
      capabilities: caps({ quad_gantry_level: NO_GANTRY }),
    });
    p.click(p.q("mesh-tilt"));
    expect(p.q("mesh-ask-tilt")).not.toBeNull();
    p.s.push(
      delta({ capabilities: { z_tilt: NO_TILT, quad_gantry_level: can } }),
    );
    // Pressed before the page has updated: nothing is sent either.
    p.q("mesh-ask-tilt-yes")?.click();
    await p.flush();
    expect(p.q("mesh-ask-tilt")).toBeNull();
    expect(p.actions()).toEqual([]);
  });

  it("offers both without the object (an older daemon), with it null, or a field missing", async () => {
    for (const c of [
      null,
      caps({ bed_mesh: null, z_tilt: null }),
      { probe: can } as never,
    ]) {
      const p = await rig({ ...idle, capabilities: c });
      expect(p.q<HTMLButtonElement>("mesh-measure")!.disabled).toBe(false);
      expect(p.q<HTMLButtonElement>("mesh-tilt")!.disabled).toBe(false);
    }
  });
});

describe("Measure and Level Z ask first and send one line once", () => {
  for (const [key, line] of [
    ["measure", "BED_MESH_CALIBRATE"],
    ["tilt", "Z_TILT_ADJUST"],
  ] as const) {
    it(`${line}: arming sends nothing; the act sends exactly one gcode.run; a second click nothing`, async () => {
      const p = await rig(idle);
      p.click(p.q(`mesh-${key}`));
      expect(p.actions()).toEqual([]);
      const askText = p.text(`mesh-ask-${key}-text`);
      expect(askText).toMatch(
        key === "measure"
          ? /^Measure the bed mesh\? The toolhead moves over the whole bed and probes .*3 × 2/
          : /^Level Z\? The Z motors move.*then Z is homed again\.$/,
      );
      const act = p.q<HTMLButtonElement>(`mesh-ask-${key}-yes`)!;
      expect(act.textContent).toBe("Confirm");
      p.click(act);
      act.click();
      flushSync();
      expect(p.actions()).toEqual([{ method: "gcode.run", params: { line } }]);
      expect(p.q(`mesh-ask-${key}`)).toBeNull();
      // Answered, the next press arms again (and sends nothing).
      p.s.answer("gcode.run", { output: [] });
      await p.flush();
      p.click(p.q(`mesh-${key}`));
      expect(p.actions()).toHaveLength(1);
    });

    it(`${line}: the X withdraws, nothing sent`, async () => {
      const p = await rig(idle);
      p.click(p.q(`mesh-${key}`));
      p.click(p.q(`mesh-ask-${key}-no`));
      expect(p.q(`mesh-ask-${key}`)).toBeNull();
      expect(p.actions()).toEqual([]);
    });

    it(`${line}: disabled with the reason while printing`, async () => {
      const p = await rig({ ...idle, daemon: daemon("printing") });
      const b = p.q<HTMLButtonElement>(`mesh-${key}`)!;
      expect(b.disabled).toBe(true);
      expect(p.text("mesh-lock")).toBe("Unavailable while a job is running.");
      expect(p.q("mesh-lock")!.className).toBe("sr-only");
      expect(p.q("mesh-mark")!.title).toBe("Unavailable while a job is running.");
      expect(b.getAttribute("aria-describedby")).toBe(p.q("mesh-lock")!.id);
      p.click(b);
      expect(p.q(`mesh-ask-${key}`)).toBeNull();
      expect(p.actions()).toEqual([]);
    });

    it(`${line}: disabled until X, Y and Z are homed, with Home all`, async () => {
      const p = await rig({
        ...idle,
        toolhead: {
          ...(ALL.toolhead as object),
          homed: { x: true, y: true, z: false },
        } as never,
      });
      const b = p.q<HTMLButtonElement>(`mesh-${key}`)!;
      expect(b.disabled).toBe(true);
      expect(p.text("mesh-homed")).toBe(
        "Z not homed: measuring and levelling need X, Y and Z homed",
      );
      expect(b.getAttribute("aria-describedby")).toBe(p.q("mesh-homed")!.id);
      p.click(p.q("mesh-home"));
      expect(p.actions()).toEqual([
        { method: "machine.home", params: { axes: [] } },
      ]);
    });
  }

  it("the question is withdrawn when the action stops being possible", async () => {
    const p = await rig(idle);
    p.click(p.q("mesh-measure"));
    expect(p.q("mesh-ask-measure")).not.toBeNull();
    p.s.push({
      topic: "objects",
      data: {
        seq: 2000,
        generation: p.app.objs.generation,
        changed: { daemon: daemon("printing") },
        added: [],
        removed: [],
      },
    });
    await p.flush();
    expect(p.q("mesh-ask-measure")).toBeNull();
    expect(p.actions()).toEqual([]);
  });

  it("Clear mesh (advanced) sends BED_MESH_CLEAR once; disabled without a mesh", async () => {
    const p = await rig(idle, "advanced");
    p.click(p.q("mesh-clear"));
    p.click(p.q("mesh-clear"));
    expect(p.actions()).toEqual([
      { method: "gcode.run", params: { line: "BED_MESH_CLEAR" } },
    ]);
    const q = await rig(
      { ...idle, mesh: { mesh: null, age_s: 0 } as never },
      "advanced",
    );
    expect(q.q<HTMLButtonElement>("mesh-clear")!.disabled).toBe(true);
    expect(q.q("mesh-clear")!.title).toBe("No mesh is held");
  });

  // Fix round of stage 3, finding 14: the panel's own guard: two presses of the act before the page updates send
  // one line.
  it("two presses of the act before the page updates send one line", async () => {
    const p = await rig(idle);
    p.click(p.q("mesh-measure"));
    const act = p.q<HTMLButtonElement>("mesh-ask-measure-yes")!;
    act.click();
    act.click();
    flushSync();
    expect(p.actions()).toEqual([
      { method: "gcode.run", params: { line: "BED_MESH_CALIBRATE" } },
    ]);
    // The X, then Confirm before the page updates: it is withdrawn,
    // so nothing is sent (the panel's own `ask.take` guard).
    const q = await rig(idle);
    q.click(q.q("mesh-tilt"));
    const keep = q.q<HTMLButtonElement>("mesh-ask-tilt-no")!;
    const yes = q.q<HTMLButtonElement>("mesh-ask-tilt-yes")!;
    keep.click();
    yes.click();
    flushSync();
    expect(q.actions()).toEqual([]);
  });

  // With the motors released the daemon enables them when it homes:
  // the panel offers Home all as with the motors on.
  it("motors released: offers Home all, which sends machine.home alone", async () => {
    const p = await rig({
      ...idle,
      toolhead: { ...(ALL.toolhead as object), homed: { x: false, y: false, z: false } } as never,
      machine: { ...(ALL.machine as object), state: "configured" } as never,
    });
    expect(p.text("mesh-homed")).toBe("X, Y, Z not homed: measuring and levelling need X, Y and Z homed");
    expect(p.q("mesh-enable")).toBeNull();
    expect(p.q<HTMLButtonElement>("mesh-home")!.disabled).toBe(false);
    p.click(p.q("mesh-home"));
    expect(p.actions()).toEqual([{ method: "machine.home", params: { axes: [] } }]);
  });

  // Finding 10: another client's mesh, tilt or homing runs.
  it("Measure, Level Z and Clear wait while the daemon runs a long command", async () => {
    const p = await rig({ ...idle, daemon: { ...D, summary: "idle", queue_running: "BED_MESH_CALIBRATE", queue_pending: 0 } as never }, "advanced");
    for (const id of ["mesh-measure", "mesh-tilt", "mesh-clear"]) {
      const b = p.q<HTMLButtonElement>(id)!;
      expect(b.disabled, id).toBe(true);
      expect(b.title, id).toBe("BED_MESH_CALIBRATE is running");
      b.click();
    }
    flushSync();
    expect(p.actions()).toEqual([]);
    expect(p.target.textContent).not.toContain("BED_MESH_CALIBRATE");
  });

  // Finding 9: Clear is refused during a job by the daemon; the page too.
  it("Clear mesh is disabled during a job and sends nothing", async () => {
    for (const st of ["printing", "paused"]) {
      const p = await rig({ ...idle, daemon: daemon(st) }, "advanced");
      const b = p.q<HTMLButtonElement>("mesh-clear")!;
      expect(b.disabled, st).toBe(true);
      expect(b.title).toBe("Unavailable while a job is running.");
      b.click();
      flushSync();
      expect(p.actions()).toEqual([]);
    }
  });
});
