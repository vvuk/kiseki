// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The resonance plot's data: the arrays the result carries, as they are.
// Nothing is computed here but the column layout uPlot wants.
import type { ResonanceResponse, ResonanceResult } from '../api/types';

export interface PlotSeries {
  label: string;
  /** CSS variable of the colour. */
  color: string;
  /** Scale: `gain` (left axis) or `coherence` (right axis, 0 to 1). */
  scale: 'gain' | 'coherence';
  dash?: number[];
  width?: number;
}

export interface PlotModel {
  /** Column 0 is the frequency, Hz; one more column per series. */
  data: (number | null)[][];
  series: PlotSeries[];
  /** Fitted modes to mark: frequency, Hz, and its label. */
  marks: { frequency: number; label: string }[];
  /** Bins left out of the fit (low coherence). */
  unused: number;
  /** Where they are, as frequency ranges in words. */
  unusedAt: string;
}

/** Whether any number of the result is not one (`serde_json` writes a
 *  non-finite float as null). */
export function hasMissing(r: ResonanceResult): boolean {
  const bad = (v: unknown): boolean => {
    if (Array.isArray(v)) return v.some(bad);
    if (typeof v === 'object' && v !== null) return Object.entries(v).some(([k, x]) => k !== 'chip_id' && bad(x));
    return v === null || (typeof v === 'number' && !Number.isFinite(v));
  };
  const p = r.plot;
  return bad([r.modes, r.candidates, r.check, r.t_s, r.tolerance, r.scale, r.alignment_ms, p.frequency, p.gain, p.coherence, p.shaped]);
}

/** The plot for one result: the measured response, the coherence, the
 *  predicted response after each candidate shaper, the fitted modes. */
export function plotModel(r: Pick<ResonanceResult, 'plot' | 'candidates' | 'suggested' | 'modes'>): PlotModel {
  const p = r.plot;
  // A point without a frequency has no place on the axis: left out.
  const at = p.frequency.map((_, i) => i).filter((i) => Number.isFinite(p.frequency[i]));
  const col = (a: readonly number[]) => at.map((i) => (Number.isFinite(a[i]) ? a[i] : null));
  const series: PlotSeries[] = [{ label: 'measured |H|', color: '--ser-0', scale: 'gain', width: 2 }];
  const data: (number | null)[][] = [col(p.frequency), col(p.gain)];
  p.shaped.forEach((s, i) => {
    const c = r.candidates[i];
    series.push({
      label: `after ${c?.shaper ?? `shaper ${i + 1}`}${i === r.suggested ? ' (suggested)' : ''}`,
      color: `--ser-${(i % 5) + 1}`,
      scale: 'gain',
      dash: i === r.suggested ? undefined : [5, 4],
      width: i === r.suggested ? 2 : 1.25,
    });
    data.push(col(s));
  });
  if (p.coherence.length) {
    series.push({ label: 'coherence', color: '--text-3', scale: 'coherence', dash: [2, 3], width: 1 });
    data.push(col(p.coherence));
  }
  return {
    data,
    series,
    marks: r.modes.filter((m) => Number.isFinite(m.frequency)).map((m) => ({ frequency: m.frequency, label: `${m.frequency.toFixed(1)} Hz` })),
    unused: p.used.filter((u) => !u).length,
    unusedAt: ranges(p.frequency, p.used),
  };
}

/** The plot for a sweep without a result: the measured response and the
 *  coherence. */
export function responseModel(r: ResonanceResponse): PlotModel {
  return plotModel({ plot: r.plot, candidates: [], suggested: 0, modes: [] });
}

/** The runs of unused bins as "5.0 to 7.0 Hz, 12.0 Hz". */
function ranges(frequency: readonly number[], used: readonly boolean[]): string {
  const out: string[] = [];
  const hz = (i: number) => (Number.isFinite(frequency[i]) ? frequency[i].toFixed(1) : '?');
  for (let i = 0; i < used.length; i++) {
    if (used[i]) continue;
    let j = i;
    while (j + 1 < used.length && !used[j + 1]) j++;
    out.push(i === j ? `${hz(i)} Hz` : `${hz(i)} to ${hz(j)} Hz`);
    i = j;
  }
  return out.join(', ');
}
