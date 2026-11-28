// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Number and time formatting for the monitor. Everything is tabular.
export const dash = '–';

export function fmt(v: number | null | undefined, digits = 0, unit = ''): string {
  if (v == null || !Number.isFinite(v)) return dash;
  return v.toFixed(digits) + (unit ? ` ${unit}` : '');
}

/** Seconds as `m:ss` or `h:mm:ss`. */
export function clock(s: number | null | undefined): string {
  if (s == null || !Number.isFinite(s)) return dash;
  const neg = s < 0;
  let x = Math.round(Math.abs(s));
  const h = Math.floor(x / 3600);
  x -= h * 3600;
  const m = Math.floor(x / 60);
  const sec = x - m * 60;
  const p = (n: number) => String(n).padStart(2, '0');
  return (neg ? '-' : '') + (h ? `${h}:${p(m)}:${p(sec)}` : `${m}:${p(sec)}`);
}

/** Milliseconds with a sensible precision. */
export function ms(s: number | null | undefined): string {
  if (s == null || !Number.isFinite(s)) return dash;
  const v = s * 1e3;
  if (v >= 10000) return `${s.toFixed(1)} s`;
  if (v >= 1000) return `${s.toFixed(2)} s`;
  return v >= 100 ? `${v.toFixed(0)} ms` : `${v.toFixed(1)} ms`;
}

/** A rate with k/M prefixes. */
export function si(v: number | null | undefined, unit = ''): string {
  if (v == null || !Number.isFinite(v)) return dash;
  const a = Math.abs(v);
  const [d, p] = a >= 1e6 ? [1e6, 'M'] : a >= 1e3 ? [1e3, 'k'] : [1, ''];
  const x = v / d;
  const digits = Math.abs(x) >= 100 || d === 1 ? 0 : 1;
  return `${x.toFixed(digits)} ${p}${unit}`.trim();
}

export function pct(v: number | null | undefined, digits = 0): string {
  if (v == null || !Number.isFinite(v)) return dash;
  return `${(v * 100).toFixed(digits)} %`;
}

/** A plain number with fixed digits, thousands as `k` above 10 000
 *  (chart legends, where the unit is shown separately). */
export function fmtNum(v: number | null | undefined, digits = 0): string {
  if (v == null || !Number.isFinite(v)) return dash;
  const a = Math.abs(v);
  if (a >= 1e6) return `${(v / 1e6).toFixed(2)}M`;
  if (a >= 1e4) return `${(v / 1e3).toFixed(1)}k`;
  return v.toFixed(digits);
}
