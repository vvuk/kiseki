// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import { describe, expect, it } from 'vitest';
import type { JobObject } from '../api/types';
import type { Bed } from './plate';
import { area, autoZoom, bedBox, dotRadius, pointsAttr, shapeOf, toSvg, viewBox } from './plate';

const bed = { x: [0, 200] as [number, number], y: [0, 100] as [number, number] };
const obj = (name: string, polygon: [number, number][], center: [number, number] | null): JobObject => ({ name, polygon, center, excluded: false, current: false });

describe('plate geometry', () => {
  it('maps bed corners to SVG corners with Y flipped', () => {
    const b = bedBox(bed);
    expect(toSvg(b, 0, 0)).toEqual([0, 100]); // front-left: bottom-left
    expect(toSvg(b, 200, 100)).toEqual([200, 0]); // back-right: top-right
    expect(toSvg(b, 0, 100)).toEqual([0, 0]);
  });

  it('honours a bed that does not start at 0', () => {
    const b = bedBox({ x: [-50, 50], y: [-20, 80] });
    expect(toSvg(b, -50, -20)).toEqual([0, 100]);
    expect(toSvg(b, 50, 80)).toEqual([100, 0]);
  });

  it('writes polygon points', () => {
    expect(pointsAttr(bedBox(bed), [[10, 10], [20, 10], [20, 30]])).toBe('10,90 20,90 20,70');
  });

  it('classifies shapes: outline, dot, none', () => {
    expect(shapeOf(obj('a', [[0, 0], [1, 0], [1, 1]], [0, 0]))).toBe('outline');
    expect(shapeOf(obj('b', [], [5, 5]))).toBe('dot');
    expect(shapeOf(obj('c', [], null))).toBe('none');
  });

  it('shows the whole bed unless asked to zoom', () => {
    expect(viewBox(bed, [obj('a', [], [10, 10])], false)).toEqual(bedBox(bed));
    expect(viewBox(bed, [obj('c', [], null)], true)).toEqual(bedBox(bed));
  });

  it('zooms to one small object, keeping the bed aspect and the object inside', () => {
    const o = obj('a', [[100, 50], [110, 50], [110, 60]], [105, 55]);
    const z = viewBox(bed, [o], true);
    expect((z.x1 - z.x0) / (z.y1 - z.y0)).toBeCloseTo(2);
    expect(z.x1 - z.x0).toBeLessThan(60);
    for (const [x, y] of o.polygon) {
      expect(x).toBeGreaterThan(z.x0);
      expect(x).toBeLessThan(z.x1);
      expect(y).toBeGreaterThan(z.y0);
      expect(y).toBeLessThan(z.y1);
    }
  });

  it('starts zoomed only when the objects cover less than half the bed each way', () => {
    const bed = { x: [0, 200] as [number, number], y: [0, 100] as [number, number] };
    const o = (x: number, y: number) => ({ name: 'o', polygon: [[x, y], [x + 10, y + 10]] as [number, number][], center: null, excluded: false, current: false });
    expect(autoZoom(bed, [o(10, 10), o(80, 30)])).toBe(true);
    expect(autoZoom(bed, [o(0, 10), o(100, 30)])).toBe(false);
    expect(autoZoom(bed, [o(10, 0), o(20, 50)])).toBe(false);
    expect(autoZoom(bed, [])).toBe(false);
    expect(autoZoom({ x: [0, 0], y: [0, 0] }, [o(1, 1)])).toBe(false);
  });

  it('zooms over 100 objects to about the bed', () => {
    const many = Array.from({ length: 100 }, (_, i) => obj(`o${i}`, [], [5 + (i % 10) * 19, 5 + Math.floor(i / 10) * 9]));
    const z = viewBox(bed, many, true);
    expect(z.x1 - z.x0).toBeGreaterThan(180);
    expect(dotRadius(z)).toBeGreaterThan(0);
  });

  it('extends the default view to objects outside the bed, keeping the bed in it', () => {
    const v = viewBox(bed, [obj('out', [], [bed.x[1] + 30, bed.y[0] - 10])], false);
    expect(v.x1).toBe(bed.x[1] + 30);
    expect(v.y0).toBe(bed.y[0] - 10);
    expect(v.x0).toBe(bed.x[0]);
    expect(v.y1).toBe(bed.y[1]);
  });

  it('falls back to the objects for a zero-size or missing bed', () => {
    const o = obj('a', [[10, 10], [30, 10], [30, 30]], null);
    for (const b of [{ x: [5, 5], y: [0, 100] } as Bed, { x: [0, 100], y: [7, 7] } as Bed, null, undefined]) {
      const v = viewBox(b, [o], false);
      expect(v.x1 - v.x0).toBeGreaterThan(20);
      expect(v.y1 - v.y0).toBeGreaterThan(20);
      expect(v.x0).toBeLessThan(10);
      expect(v.x1).toBeGreaterThan(30);
    }
    expect(viewBox(null, [], false)).toEqual({ x0: 0, y0: 0, x1: 100, y1: 100 });
  });

  it('orders by outline area, dots and bare objects last', () => {
    expect(area(obj('big', [[0, 0], [10, 0], [10, 10]], null))).toBe(100);
    expect(area(obj('dot', [], [1, 1]))).toBe(0);
  });
});
