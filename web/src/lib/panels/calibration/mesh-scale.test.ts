// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The height map's colour scale and figures: direction (below 0 cool,
// above 0 warm), the midpoint at 0 whatever the mesh's own range, the
// symmetric span, lightness moving away from the midpoint on each side,
// and the figures read off a mesh with known values.
import { describe, expect, it } from "vitest";
import type { MeshState } from "../../api/types";
import {
  cellShowsValue,
  contrast,
  inkOn,
  lightness,
  meshFigures,
  meshScale,
  parseColor,
  pointLabel,
  posMm,
  signedMm,
} from "./mesh-scale";

// The light scheme's tokens (theme.css): --cool, --surface-2, --hot.
const LIGHT = { low: "#1d5fd6", mid: "#eef0f3", high: "#c2570c" };
// The dark scheme's.
const DARK = { low: "#6aa5ff", mid: "#1d232d", high: "#ff9a4d" };

const rgb = (c: string) => parseColor(c)!;
/** Blue minus red: positive for a cool colour, negative for a warm one. */
const coolness = (c: string) => rgb(c)[2] - rgb(c)[0];

describe("the colour scale", () => {
  it("maps the lowest to the cool end, the highest to the warm end, 0 to the neutral midpoint", () => {
    const s = meshScale(-0.2, 0.2, LIGHT);
    expect(s.color(-0.2)).toBe(LIGHT.low);
    expect(s.color(0.2)).toBe(LIGHT.high);
    expect(s.color(0)).toBe(LIGHT.mid);
    expect(coolness(s.color(-0.1))).toBeGreaterThan(0);
    expect(coolness(s.color(0.1))).toBeLessThan(0);
    expect(s.t(-0.2)).toBe(-1);
    expect(s.t(0.2)).toBe(1);
    expect(s.t(0)).toBe(0);
  });

  it("is symmetric around 0 using max(|min|, |max|): 0 stays the midpoint for a lopsided mesh", () => {
    const s = meshScale(-0.05, 0.2, LIGHT);
    expect(s.span).toBe(0.2);
    expect(s.color(0)).toBe(LIGHT.mid);
    expect(s.t(-0.05)).toBeCloseTo(-0.25, 12);
    expect(s.t(0.05)).toBeCloseTo(0.25, 12);
    // The lowest point is only a quarter of the way to the cool end.
    expect(s.color(-0.05)).not.toBe(LIGHT.low);
    expect(s.color(0.2)).toBe(LIGHT.high);
    // Equal distances from 0 are equally far from the midpoint's lightness.
    const m = lightness(LIGHT.mid);
    expect(Math.abs(lightness(s.color(-0.05)) - m)).toBeGreaterThan(0);
    const t = meshScale(-0.3, 0.1, LIGHT);
    expect(t.span).toBe(0.3);
    expect(t.color(-0.3)).toBe(LIGHT.low);
    expect(t.t(0.1)).toBeCloseTo(1 / 3, 12);
    // Beyond the span: clamped to the ends.
    expect(t.color(-9)).toBe(LIGHT.low);
    expect(t.color(9)).toBe(LIGHT.high);
  });

  it("a flat mesh (span 0) is all midpoint", () => {
    const s = meshScale(0, 0, LIGHT);
    expect(s.span).toBe(0);
    expect(s.color(0)).toBe(LIGHT.mid);
    expect(s.t(0)).toBe(0);
  });

  for (const [name, ends, dir] of [
    ["light", LIGHT, -1],
    ["dark", DARK, 1],
  ] as const) {
    it(`the lightness moves monotonically away from 0 on each side (${name} scheme: ${dir < 0 ? "darker" : "brighter"})`, () => {
      const s = meshScale(-1, 1, ends);
      for (const side of [-1, 1]) {
        let prev = lightness(s.color(0));
        for (let k = 1; k <= 20; k++) {
          const l = lightness(s.color((side * k) / 20));
          expect(Math.sign(l - prev)).toBe(dir);
          prev = l;
        }
      }
      // Contrast to the midpoint grows with the distance from 0 too.
      expect(contrast(s.color(-1), ends.mid)).toBeGreaterThan(
        contrast(s.color(-0.5), ends.mid),
      );
      expect(contrast(s.color(1), ends.mid)).toBeGreaterThan(
        contrast(s.color(0.5), ends.mid),
      );
    });
  }

  it("the legend stops run from the cool end through the midpoint to the warm end", () => {
    const st = meshScale(-0.1, 0.1, LIGHT).stops(9);
    expect(st).toHaveLength(9);
    expect(st[0]).toBe(LIGHT.low);
    expect(st[4]).toBe(LIGHT.mid);
    expect(st[8]).toBe(LIGHT.high);
  });

  it("reads the theme colour forms and picks the legible ink", () => {
    expect(parseColor("#abc")).toEqual([0xaa, 0xbb, 0xcc]);
    expect(parseColor("rgb(1, 2, 3)")).toEqual([1, 2, 3]);
    expect(parseColor("rgb(1 2 3 / 50%)")).toEqual([1, 2, 3]);
    expect(parseColor("var(--x)")).toBeNull();
    expect(inkOn("#1d5fd6", ["#161a22", "#f3f4f6"])).toBe("#f3f4f6");
    expect(inkOn("#eef0f3", ["#161a22", "#f3f4f6"])).toBe("#161a22");
  });
});

/** Rows by Y from min Y: z[0] is at Y 20, z[1] at Y 120. */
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

describe("the mesh figures", () => {
  it("range, highest, lowest and points from a mesh with known values", () => {
    const f = meshFigures(MESH);
    expect([f.nx, f.ny, f.points]).toEqual([3, 2, 6]);
    expect(f.range).toBeCloseTo(0.18, 12);
    expect(f.highest).toEqual({ i: 1, j: 1, x: 110, y: 120, z: 0.1 });
    expect(f.lowest).toEqual({ i: 0, j: 0, x: 10, y: 20, z: -0.08 });
    expect(f.xs).toEqual([10, 110, 210]);
    expect(f.ys).toEqual([20, 120]);
  });

  it("leaves a point that is not a number out", () => {
    const f = meshFigures({
      ...MESH,
      z: [
        [NaN, 0.01],
        [0.02, -0.01],
      ],
    });
    expect(f.lowest!.z).toBe(-0.01);
    expect(f.highest!.z).toBe(0.02);
    expect(meshFigures({ ...MESH, z: [] }).range).toBeNull();
  });

  it("writes heights signed with a true minus, 3 decimals, in mm", () => {
    expect(signedMm(0.012)).toBe("+0.012");
    expect(signedMm(-0.05)).toBe("−0.050");
    expect(signedMm(0)).toBe("0.000");
    expect(signedMm(-0.0001)).toBe("0.000");
    expect(signedMm(null)).toBe("–");
    expect(posMm(117.5)).toBe("117.5");
    expect(posMm(20)).toBe("20");
    expect(pointLabel({ x: 10, y: 20, z: -0.08 })).toBe(
      "X 10, Y 20: −0.080 mm",
    );
    expect(pointLabel({ x: 110, y: 120, z: 0.1 })).toBe(
      "X 110, Y 120: +0.100 mm",
    );
  });

  it("shows a value in a cell only when the cell is large enough", () => {
    expect(cellShowsValue(46, 20)).toBe(true);
    expect(cellShowsValue(45, 40)).toBe(false);
    expect(cellShowsValue(80, 19)).toBe(false);
  });
});
