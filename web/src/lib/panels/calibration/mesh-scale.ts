// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The Bed mesh panel's pure parts: the diverging colour scale of the
// height map and the figures read off a mesh. Nothing here touches the
// DOM; the panel reads the theme's colours and hands them in.
import type { MeshState } from "../../api/types";

// ---- Colours.

export type Rgb = [number, number, number];

/** A CSS colour as the theme writes it (`#rgb`, `#rrggbb`, `rgb(r g b)`,
 *  `rgb(r, g, b)`), channels 0..255; null for anything else. */
export function parseColor(s: string): Rgb | null {
  const t = s.trim().toLowerCase();
  let m = /^#([0-9a-f]{3})$/.exec(t);
  if (m) return [0, 1, 2].map((i) => parseInt(m![1][i] + m![1][i], 16)) as Rgb;
  m = /^#([0-9a-f]{6})([0-9a-f]{2})?$/.exec(t);
  if (m)
    return [0, 2, 4].map((i) => parseInt(m![1].slice(i, i + 2), 16)) as Rgb;
  m = /^rgba?\(\s*([\d.]+)[\s,]+([\d.]+)[\s,]+([\d.]+)/.exec(t);
  if (m) return [Number(m[1]), Number(m[2]), Number(m[3])];
  return null;
}

const toLinear = (c: number) => {
  const v = c / 255;
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
};
const fromLinear = (v: number) => {
  const c =
    v <= 0.0031308 ? 12.92 * v : 1.055 * Math.max(v, 0) ** (1 / 2.4) - 0.055;
  return Math.round(Math.min(1, Math.max(0, c)) * 255);
};

type Lab = [number, number, number];

/** sRGB to OKLab (L 0..1). */
export function toOklab([r, g, b]: Rgb): Lab {
  const [lr, lg, lb] = [toLinear(r), toLinear(g), toLinear(b)];
  const l = Math.cbrt(
    0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb,
  );
  const m = Math.cbrt(
    0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb,
  );
  const s = Math.cbrt(
    0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb,
  );
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

function fromOklab([L, a, b]: Lab): Rgb {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return [
    fromLinear(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
    fromLinear(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
    fromLinear(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s),
  ];
}

const hex = (c: Rgb) =>
  `#${c.map((v) => v.toString(16).padStart(2, "0")).join("")}`;

/** The perceived lightness of a colour (OKLab L, 0..1; NaN when the
 *  colour does not parse). */
export function lightness(s: string): number {
  const c = parseColor(s);
  return c ? toOklab(c)[0] : NaN;
}

/** WCAG relative luminance. */
function luminance(c: Rgb): number {
  const [r, g, b] = c.map(toLinear);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

/** WCAG contrast ratio of two colours (1..21; 1 when one does not parse). */
export function contrast(a: string, b: string): number {
  const x = parseColor(a);
  const y = parseColor(b);
  if (!x || !y) return 1;
  const [hi, lo] = [luminance(x), luminance(y)].sort((p, q) => q - p);
  return (hi + 0.05) / (lo + 0.05);
}

/** Of `inks`, the one that reads best on `bg`. */
export function inkOn(bg: string, inks: string[]): string {
  let best = inks[0];
  for (const i of inks) if (contrast(i, bg) > contrast(best, bg)) best = i;
  return best;
}

/** The three colours of the scale: below zero, zero, above zero. */
export interface ScaleEnds {
  low: string;
  mid: string;
  high: string;
}

/** The height map's colour scale: diverging around 0 mm and symmetric,
 *  so 0 is always the midpoint whatever the mesh's own min and max. */
export interface MeshScale {
  /** Half the scale's width, mm: max(|min|, |max|) (0: a flat mesh). */
  span: number;
  /** Where `z` sits, -1 (−span or lower) .. 0 (0 mm) .. 1 (+span or higher). */
  t(z: number): number;
  /** The colour of `z` (`#rrggbb`). */
  color(z: number): string;
  /** `n` (at least 2) colours from −span to +span, for the legend. */
  stops(n: number): string[];
}

/** The scale for heights from `min` to `max` mm. Colours are mixed in
 *  OKLab from `mid` (at 0) toward `low` (below) or `high` (above), so the
 *  lightness moves monotonically away from 0 on each side: with the
 *  light scheme's tokens (a light neutral, a deep blue, a deep orange)
 *  the map darkens away from 0; with the dark scheme's (a dark neutral,
 *  lighter blue and orange) it brightens. Either way the contrast to the
 *  panel grows with the distance from 0. A colour that does not parse
 *  falls back to grey. */
export function meshScale(
  min: number,
  max: number,
  ends: ScaleEnds,
): MeshScale {
  const grey: Rgb = [136, 136, 136];
  const [lo, mid, hi] = [ends.low, ends.mid, ends.high].map((c) =>
    toOklab(parseColor(c) ?? grey),
  );
  const span = Math.max(
    Math.abs(Number.isFinite(min) ? min : 0),
    Math.abs(Number.isFinite(max) ? max : 0),
  );
  const t = (z: number) =>
    !Number.isFinite(z) || span === 0 ? 0 : Math.max(-1, Math.min(1, z / span));
  const at = (u: number): string => {
    const end = u < 0 ? lo : hi;
    const k = Math.abs(u);
    return hex(
      fromOklab([
        mid[0] + (end[0] - mid[0]) * k,
        mid[1] + (end[1] - mid[1]) * k,
        mid[2] + (end[2] - mid[2]) * k,
      ]),
    );
  };
  return {
    span,
    t,
    color: (z) => at(t(z)),
    stops: (n) =>
      Array.from({ length: Math.max(2, n) }, (_, i) =>
        at(-1 + (2 * i) / (Math.max(2, n) - 1)),
      ),
  };
}

// ---- Figures.

/** One point of the mesh: its indices, bed position (mm) and height. */
export interface MeshPoint {
  /** X index (column). */
  i: number;
  /** Y index (row; row 0 at the lowest Y). */
  j: number;
  x: number;
  y: number;
  z: number;
}

export interface MeshFigures {
  /** Points along X and Y (the rows' length and the row count of `z`). */
  nx: number;
  ny: number;
  points: number;
  /** Bed X of each column and Y of each row, mm. */
  xs: number[];
  ys: number[];
  highest: MeshPoint | null;
  lowest: MeshPoint | null;
  /** highest − lowest, mm (null: no finite point). */
  range: number | null;
}

/** The position of index `k` of `n` points evenly from `a` to `b`. */
function along(a: number, b: number, n: number, k: number): number {
  return n <= 1 ? a : a + ((b - a) * k) / (n - 1);
}

/** The figures of `mesh`, read off its points (`z[j][i]`, one row per Y
 *  from `min` to `max`, X across). A point that is not a finite number is
 *  left out of the highest, lowest and range. */
export function meshFigures(mesh: MeshState): MeshFigures {
  const ny = mesh.z.length;
  const nx = ny ? Math.max(...mesh.z.map((r) => r.length)) : 0;
  const xs = Array.from({ length: nx }, (_, i) =>
    along(mesh.min[0], mesh.max[0], nx, i),
  );
  const ys = Array.from({ length: ny }, (_, j) =>
    along(mesh.min[1], mesh.max[1], ny, j),
  );
  let highest: MeshPoint | null = null;
  let lowest: MeshPoint | null = null;
  mesh.z.forEach((row, j) =>
    row.forEach((z, i) => {
      if (!Number.isFinite(z)) return;
      const p = { i, j, x: xs[i], y: ys[j], z };
      if (!highest || z > highest.z) highest = p;
      if (!lowest || z < lowest.z) lowest = p;
    }),
  );
  const h = highest as MeshPoint | null;
  const l = lowest as MeshPoint | null;
  return {
    nx,
    ny,
    points: mesh.z.reduce((n, r) => n + r.length, 0),
    xs,
    ys,
    highest: h,
    lowest: l,
    range: h && l ? h.z - l.z : null,
  };
}

/** A height, mm, signed, 3 decimals: `+0.012`, `−0.050` (a true minus),
 *  `0.000` for what rounds to zero; `–` for no number. */
export function signedMm(z: number | null | undefined, digits = 3): string {
  if (z == null || !Number.isFinite(z)) return "–";
  const r = Math.abs(z).toFixed(digits);
  if (Number(r) === 0) return r;
  return `${z > 0 ? "+" : "−"}${r}`;
}

/** A bed position, mm: at most one decimal, none when whole (`20`, `117.5`). */
export function posMm(v: number): string {
  if (!Number.isFinite(v)) return "–";
  const r = Math.round(v * 10) / 10;
  return Number.isInteger(r) ? String(r) : r.toFixed(1);
}

/** The accessible label (and hover text) of a point. */
export function pointLabel(p: { x: number; y: number; z: number }): string {
  return `X ${posMm(p.x)}, Y ${posMm(p.y)}: ${signedMm(p.z)} mm`;
}

/** Cells at least this large (px) show their value in them. */
export const CELL_TEXT_W = 46;
export const CELL_TEXT_H = 20;

/** Whether a cell of `w` × `h` px shows its value. */
export function cellShowsValue(w: number, h: number): boolean {
  return w >= CELL_TEXT_W && h >= CELL_TEXT_H;
}
