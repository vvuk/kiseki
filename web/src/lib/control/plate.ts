// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Geometry of the plate view: bed coordinates (Y up, as the machine
// moves) to SVG coordinates (Y down), so the bed is seen from above with
// the Y axis pointing up the page.
import type { JobObject } from '../api/types';

export interface Bed {
  x: [number, number];
  y: [number, number];
}

/** A viewport in bed coordinates. */
export interface Box {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

export const bedBox = (b: Bed): Box => ({ x0: b.x[0], y0: b.y[0], x1: b.x[1], y1: b.y[1] });

/** Bed point to SVG point inside `box`: the box's lower-left corner is
 *  (0, height), its upper-right corner (width, 0). */
export function toSvg(box: Box, x: number, y: number): [number, number] {
  return [x - box.x0, box.y1 - y];
}

/** `points` attribute of a polygon. */
export function pointsAttr(box: Box, poly: [number, number][]): string {
  return poly.map(([x, y]) => toSvg(box, x, y).map((v) => +v.toFixed(3)).join(',')).join(' ');
}

/** A bed that can be drawn: finite, with a positive size. */
export function bedUsable(b: Bed | null | undefined): b is Bed {
  return !!b && [...b.x, ...b.y].every(Number.isFinite) && b.x[1] > b.x[0] && b.y[1] > b.y[0];
}

/** The extent of every outline point and centre; null with none. */
export function extent(objects: JobObject[]): Box | null {
  let x0 = Infinity;
  let y0 = Infinity;
  let x1 = -Infinity;
  let y1 = -Infinity;
  const add = (x: number, y: number) => {
    x0 = Math.min(x0, x);
    y0 = Math.min(y0, y);
    x1 = Math.max(x1, x);
    y1 = Math.max(y1, y);
  };
  for (const o of objects) {
    for (const [x, y] of o.polygon) add(x, y);
    if (o.center) add(o.center[0], o.center[1]);
  }
  return Number.isFinite(x0) ? { x0, y0, x1, y1 } : null;
}

/** The part of the bed to draw. By default the bed joined with the extent
 *  of the objects, so an object outside the bed limits is still seen. With
 *  `zoom`, the box around every object (outline points and centres),
 *  padded, at the bed's aspect: a plate with one small object is then
 *  readable. A missing or zero-size bed falls back to the objects' extent
 *  (padded); with neither, a 100 mm square. */
export function viewBox(bed: Bed | null | undefined, objects: JobObject[], zoom: boolean): Box {
  const ok = bedUsable(bed);
  const full = ok ? bedBox(bed) : null;
  const ext = extent(objects);
  if (full && !zoom) {
    if (!ext) return full;
    return { x0: Math.min(full.x0, ext.x0), y0: Math.min(full.y0, ext.y0), x1: Math.max(full.x1, ext.x1), y1: Math.max(full.y1, ext.y1) };
  }
  if (!ext) return full ?? { x0: 0, y0: 0, x1: 100, y1: 100 };
  let { x0, y0, x1, y1 } = ext;
  // Pad by 15 % of the larger side, at least 5 mm; with a bed, keep its
  // aspect so the scale is the same on both axes.
  const pad = Math.max(5, 0.15 * Math.max(x1 - x0, y1 - y0));
  x0 -= pad;
  y0 -= pad;
  x1 += pad;
  y1 += pad;
  let W = Math.max(x1 - x0, 1);
  let H = Math.max(y1 - y0, 1);
  if (full) {
    const aspect = (full.x1 - full.x0) / (full.y1 - full.y0);
    if (W / H < aspect) W = H * aspect;
    else H = W / aspect;
  }
  const cx = (x0 + x1) / 2;
  const cy = (y0 + y1) / 2;
  return { x0: cx - W / 2, y0: cy - H / 2, x1: cx + W / 2, y1: cy + H / 2 };
}

/** Whether the plate starts zoomed to the objects: they cover less
 *  than half the bed each way (no usable bed or no extent: no). */
export function autoZoom(bed: Bed | null | undefined, objects: JobObject[]): boolean {
  const e = extent(objects);
  if (!bedUsable(bed) || !e) return false;
  return e.x1 - e.x0 < (bed.x[1] - bed.x[0]) / 2 && e.y1 - e.y0 < (bed.y[1] - bed.y[0]) / 2;
}

/** Bounding-box area of an object's outline (0 for a dot or nothing):
 *  the plate draws larger shapes first, so a smaller one is above and
 *  takes the click where they overlap. */
export function area(o: JobObject): number {
  if (o.polygon.length < 3) return 0;
  const e = extent([{ ...o, center: null }])!;
  return (e.x1 - e.x0) * (e.y1 - e.y0);
}

/** Marker size (mm in bed units) for centre dots: about 2 % of the larger
 *  side of the viewport, so a dot is visible on a 350 mm bed and in a
 *  zoomed view alike. */
export function dotRadius(box: Box): number {
  return Math.max(box.x1 - box.x0, box.y1 - box.y0) * 0.02;
}

/** How an object is drawn. */
export type Shape = 'outline' | 'dot' | 'none';
export function shapeOf(o: JobObject): Shape {
  if (o.polygon.length >= 3) return 'outline';
  if (o.center) return 'dot';
  return 'none';
}
