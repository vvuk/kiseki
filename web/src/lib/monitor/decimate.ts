// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Drawing helpers: index lookup and min/max decimation, so a chart draws at
// most two points per pixel column however much data the window holds.

export type Col = ArrayLike<number | null>;

/** First index with t[i] >= x (t ascending). */
export function lowerBound(t: ArrayLike<number>, x: number): number {
  let lo = 0;
  let hi = t.length;
  while (lo < hi) {
    const m = (lo + hi) >>> 1;
    if (t[m] < x) lo = m + 1;
    else hi = m;
  }
  return lo;
}

/**
 * Data for the samples in [i0, i1), aligned for a chart: when there are
 * more than 2 * buckets samples, each bucket becomes two points (its first
 * time with every series' minimum, its last time with every maximum), so
 * a dip or a spike shorter than a pixel still shows. Nulls are gaps; a
 * bucket with no value for a series stays a gap.
 */
export function decimate(
  t: ArrayLike<number>,
  cols: Col[],
  i0: number,
  i1: number,
  buckets: number,
): [number[], ...(number | null)[][]] {
  const n = Math.max(0, i1 - i0);
  const xs: number[] = [];
  const ys: (number | null)[][] = cols.map(() => []);
  if (n <= 2 * buckets) {
    for (let i = i0; i < i1; i++) xs.push(t[i]);
    cols.forEach((c, k) => {
      const y = ys[k];
      for (let i = i0; i < i1; i++) y.push(c[i] ?? null);
    });
    return [xs, ...ys];
  }
  const ta = t[i0];
  const span = t[i1 - 1] - ta || 1;
  let i = i0;
  for (let b = 0; b < buckets && i < i1; b++) {
    const end = b === buckets - 1 ? t[i1 - 1] + 1 : ta + (span * (b + 1)) / buckets;
    const s = i;
    while (i < i1 && t[i] < end) i++;
    if (i === s) continue;
    if (i - s === 1) {
      xs.push(t[s]);
      cols.forEach((c, k) => ys[k].push(c[s] ?? null));
      continue;
    }
    xs.push(t[s], t[i - 1]);
    cols.forEach((c, k) => {
      let lo = Infinity;
      let hi = -Infinity;
      for (let j = s; j < i; j++) {
        const v = c[j];
        if (v == null) continue;
        if (v < lo) lo = v;
        if (v > hi) hi = v;
      }
      const y = ys[k];
      if (lo === Infinity) y.push(null, null);
      else y.push(lo, hi);
    });
  }
  return [xs, ...ys];
}

/** Per-bucket minimum of one series (the heat strip's "worst moment"). */
export function bucketMin(
  t: ArrayLike<number>,
  c: Col,
  t0: number,
  t1: number,
  buckets: number,
): (number | null)[] {
  const out: (number | null)[] = new Array(buckets).fill(null);
  const span = t1 - t0;
  if (span <= 0) return out;
  for (let i = lowerBound(t, t0); i < t.length && t[i] <= t1; i++) {
    const v = c[i];
    if (v == null) continue;
    const b = Math.min(buckets - 1, Math.floor(((t[i] - t0) / span) * buckets));
    const o = out[b];
    if (o === null || v < o) out[b] = v;
  }
  return out;
}
