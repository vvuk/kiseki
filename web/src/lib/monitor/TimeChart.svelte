<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts" module>
  export interface SeriesSpec {
    /** Column id in the store. */
    id: string;
    label: string;
    color: string;
    dash?: number[];
    width?: number;
    /** Scale applied to the column before drawing (e.g. 1e3 for ms). */
    k?: number;
  }
  export interface Threshold {
    value: number;
    label: string;
    color: string;
  }
</script>

<script lang="ts">
  import uPlot from 'uplot';
  import 'uplot/dist/uPlot.min.css';
  import { onDestroy } from 'svelte';
  import { cssVar, theme } from '../theme.svelte';
  import { decimate, lowerBound } from './decimate';
  import { clock, dash as noValue } from './format';
  import type { MonitorView } from './view.svelte';

  interface Props {
    view: MonitorView;
    series: SeriesSpec[];
    thresholds?: Threshold[];
    /** Unit shown after hover values and as the axis label. */
    unit: string;
    digits?: number;
    /** Lower and upper bounds the y scale always includes. */
    yMin?: number;
    yMax?: number;
    height?: number;
    label: string;
  }
  let { view, series, thresholds = [], unit, digits = 0, yMin = 0, yMax, height = 150, label }: Props = $props();

  let host: HTMLDivElement;
  let plot: uPlot | null = null;
  let width = 300;

  const key = $derived(
    JSON.stringify([series.map((s) => [s.id, s.color, s.dash]), view.epoch, theme.version, height]),
  );

  function build(): void {
    plot?.destroy();
    const axis = cssVar('--text-3');
    const grid = cssVar('--grid');
    const font = `11px ${cssVar('--font')}`;
    const fmtV = (v: number | null) => (v == null ? noValue : `${v.toFixed(digits)} ${unit}`.trim());
    const opts: uPlot.Options = {
      width,
      height,
      pxAlign: 0,
      scales: {
        x: { time: false },
        y: {
          range: (_u, lo, hi) => {
            const tmax = Math.max(yMax ?? -Infinity, ...thresholds.map((t) => t.value * 1.15));
            let a = Math.min(lo ?? yMin, yMin);
            let b = Math.max(hi ?? 1, tmax, a + 1e-9);
            if (!Number.isFinite(a)) a = 0;
            if (!Number.isFinite(b)) b = 1;
            const pad = (b - a) * 0.06;
            return [a < 0 ? a - pad : a, b + pad];
          },
        },
      },
      series: [
        { label: 'time', value: (_u, v) => (v == null ? noValue : clock(v)) },
        ...series.map((s) => ({
          label: s.label,
          stroke: s.color,
          width: s.width ?? 1.5,
          dash: s.dash,
          points: { show: false },
          value: (_u: uPlot, v: number | null) => fmtV(v),
        })),
      ],
      axes: [
        {
          stroke: axis,
          font,
          grid: { stroke: grid, width: 1 },
          ticks: { stroke: grid, width: 1, size: 4 },
          values: (_u, splits) => splits.map((v) => clock(v)),
          space: 64,
        },
        {
          stroke: axis,
          font,
          size: 48,
          grid: { stroke: grid, width: 1 },
          ticks: { show: false },
          values: (_u, splits) => splits.map((v) => trim(v)),
          space: 28,
        },
      ],
      cursor: {
        sync: { key: 'kiseki-monitor' },
        drag: { x: true, y: false, setScale: false },
        points: { size: 6 },
      },
      legend: { live: true },
      hooks: {
        draw: [drawOverlay],
        setSelect: [
          (u) => {
            const s = u.select;
            if (s.width > 4) {
              const a = u.posToVal(s.left, 'x');
              const b = u.posToVal(s.left + s.width, 'x');
              void view.zoomTo(a, b);
            }
            u.setSelect({ left: 0, top: 0, width: 0, height: 0 }, false);
          },
        ],
      },
    };
    plot = new uPlot(opts, data(), host);
  }

  function trim(v: number): string {
    const a = Math.abs(v);
    if (a >= 1e6) return `${+(v / 1e6).toFixed(1)}M`;
    if (a >= 1e4) return `${+(v / 1e3).toFixed(0)}k`;
    return String(+v.toFixed(3));
  }

  /** Thresholds as labelled dashed lines, events as markers on the time axis. */
  function drawOverlay(u: uPlot): void {
    const ctx = u.ctx;
    const { left, top, width: w, height: h } = u.bbox;
    const dpr = devicePixelRatio || 1;
    ctx.save();
    ctx.beginPath();
    ctx.rect(left, top, w, h);
    ctx.clip();
    const [t0, t1] = view.range;
    for (const e of view.store.events) {
      if (e.t_s < t0 || e.t_s > t1) continue;
      const x = Math.round(u.valToPos(e.t_s, 'x', true)) + 0.5;
      ctx.strokeStyle = e.level === 'fault' ? cssVar('--fault') : e.level === 'warn' ? cssVar('--warn') : cssVar('--text-3');
      ctx.globalAlpha = e.level === 'info' ? 0.55 : 0.9;
      ctx.lineWidth = dpr;
      ctx.setLineDash([2 * dpr, 3 * dpr]);
      ctx.beginPath();
      ctx.moveTo(x, top);
      ctx.lineTo(x, top + h);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = ctx.strokeStyle;
      ctx.beginPath();
      ctx.moveTo(x - 4 * dpr, top);
      ctx.lineTo(x + 4 * dpr, top);
      ctx.lineTo(x, top + 6 * dpr);
      ctx.fill();
    }
    ctx.globalAlpha = 1;
    ctx.font = `${10 * dpr}px ${cssVar('--font')}`;
    ctx.textAlign = 'left';
    ctx.textBaseline = 'bottom';
    for (const t of thresholds) {
      const y = Math.round(u.valToPos(t.value, 'y', true)) + 0.5;
      ctx.strokeStyle = t.color;
      ctx.lineWidth = dpr;
      ctx.setLineDash([5 * dpr, 4 * dpr]);
      ctx.beginPath();
      ctx.moveTo(left, y);
      ctx.lineTo(left + w, y);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillStyle = t.color;
      ctx.fillText(t.label, left + 4 * dpr, y - 2 * dpr);
    }
    ctx.restore();
  }

  function data(): uPlot.AlignedData {
    const st = view.store;
    const [t0, t1] = view.range;
    const i0 = Math.max(0, lowerBound(st.t, t0) - 1);
    const i1 = Math.min(st.t.length, lowerBound(st.t, t1) + 1);
    const cols = series.map((s) => st.cols.get(s.id) ?? []);
    const buckets = Math.max(50, Math.floor(width / 2));
    const out = decimate(st.t, cols, i0, i1, buckets);
    series.forEach((s, j) => {
      const k = s.k;
      if (k && k !== 1) out[j + 1] = (out[j + 1] as (number | null)[]).map((v) => (v == null ? null : v * k));
    });
    return out as uPlot.AlignedData;
  }

  function update(): void {
    if (!plot) return;
    const [t0, t1] = view.range;
    plot.batch(() => {
      plot!.setData(data());
      plot!.setScale('x', { min: t0, max: t1 });
    });
  }

  $effect(() => {
    void key;
    build();
    update();
  });

  $effect(() => {
    void view.tick;
    void view.range;
    update();
  });

  $effect(() => {
    const ro = new ResizeObserver(() => {
      const w = Math.max(200, Math.floor(host.clientWidth));
      if (w !== width) {
        width = w;
        plot?.setSize({ width, height });
        update();
      }
    });
    ro.observe(host);
    return () => ro.disconnect();
  });

  onDestroy(() => plot?.destroy());
</script>

<figure class="chart" aria-label={label}>
  <figcaption>{label}{unit ? ` (${unit})` : ''}</figcaption>
  <div bind:this={host} class="plot"></div>
</figure>

<style>
  .chart {
    margin: 0;
    min-width: 0;
  }
  figcaption {
    font-size: var(--f-sm);
    color: var(--text-2);
    margin-bottom: var(--s1);
  }
  .plot {
    width: 100%;
    min-width: 0;
  }
  .plot :global(.uplot) {
    font-family: var(--font);
    width: 100% !important;
  }
  .plot :global(.u-legend) {
    font-size: var(--f-xs);
    color: var(--text-2);
    text-align: left;
    margin-top: 2px;
    font-variant-numeric: tabular-nums;
  }
  .plot :global(.u-legend .u-series) {
    padding: 0 var(--s2) 0 0;
  }
  .plot :global(.u-legend .u-series > *) {
    padding: 1px 2px;
  }
  .plot :global(.u-legend .u-marker) {
    width: 10px;
    height: 3px;
    border-radius: 2px;
    margin-right: 4px;
  }
  .plot :global(.u-legend .u-value) {
    color: var(--text);
    min-width: 5.5em;
    display: inline-block;
  }
  .plot :global(.u-select) {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
  }
  .plot :global(.u-cursor-x),
  .plot :global(.u-cursor-y) {
    border-color: var(--text-3) !important;
  }
</style>
