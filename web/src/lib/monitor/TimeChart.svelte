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
    /** A soft fill under the line (single-quantity charts). */
    fill?: boolean;
    /** Left out of the legend (a reference line such as "least since start"
     *  whose value an aside already shows). */
    quiet?: boolean;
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
  import { onDestroy, untrack } from 'svelte';
  import { cssVar, theme } from '../theme.svelte';
  import { decimate, lowerBound } from './decimate';
  import { clock, dash as noValue, fmtNum } from './format';
  import type { MonitorView } from './view.svelte';
  import type { Series } from './store';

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
    /** A fixed plot height, px; without it the plot fills the height its
     *  container gives the chart (a panel's body), at least `minHeight`. */
    height?: number;
    minHeight?: number;
    label: string;
    /** Thresholds always in view (false: the scale follows the data and an
     *  off-scale threshold shows as an edge label). */
    thresholdsInScale?: boolean;
    /** Upper bound of the y scale (a spike above it is clipped at the
     *  top: the interesting range stays readable). */
    yCap?: number;
    /** Shown over the plot when the window holds no value. */
    empty?: string;
    /** Columns on a time base of their own (default: the snapshots'). */
    source?: Series;
  }
  let {
    view,
    series,
    thresholds = [],
    unit,
    digits = 0,
    yMin = 0,
    yMax,
    height,
    minHeight = 90,
    label,
    thresholdsInScale = true,
    yCap = Infinity,
    empty = 'No data in this window',
    source,
  }: Props = $props();

  let host: HTMLDivElement;
  let plot: uPlot | null = null;
  let width = 300;
  let plotH = untrack(() => height ?? minHeight);
  /** Hovered data index (null: show the latest values). */
  let hover = $state<number | null>(null);
  let hoverT = $state<number | null>(null);
  /** The chart a drag started on: only it turns the selection into a zoom
   *  (the selection is synced to every chart). */
  let dragging = false;
  let hasData = true;
  /** Thresholds above the shown scale (named in the legend line). */
  let above = $state<string[]>([]);

  const fmtV = (v: number | null | undefined) => (v == null || !Number.isFinite(v) ? noValue : fmtNum(v, digits));

  /** Legend values: hovered, or the newest non-null raw value. */
  const legend = $derived.by(() => {
    void view.tick;
    const st = source ?? view.store;
    const t1 = view.range[1];
    return series.map((s, j) => {
      let v: number | null = null;
      if (hover != null && plot) {
        const d = plot.data[j + 1] as (number | null)[] | undefined;
        v = d?.[hover] ?? null;
      } else {
        const c = st.cols.get(s.id);
        if (c) {
          // Newest at or before the shown end (paused or zoomed: its end).
          let i = Math.min(c.length, lowerBound(st.t, t1 + 1e-9)) - 1;
          const stop = Math.max(0, i - 40);
          while (i >= stop && c[i] == null) i--;
          v = i >= stop && c[i] != null ? (c[i] as number) * (s.k ?? 1) : null;
        }
      }
      return { s, v };
    });
  });

  const key = $derived(
    JSON.stringify([series.map((s) => [s.id, s.color, s.dash]), view.epoch, theme.version]),
  );

  function build(): void {
    plot?.destroy();
    const axis = cssVar('--text-3');
    const grid = cssVar('--grid');
    const font = `11px ${cssVar('--font')}`;
    const opts: uPlot.Options = {
      width,
      height: plotH,
      pxAlign: 0,
      scales: {
        x: { time: false },
        y: {
          range: (_u, lo, hi) => {
            const tmax = Math.max(yMax ?? -Infinity, ...(thresholdsInScale ? thresholds.map((t) => t.value * 1.15) : []));
            let a = Math.min(lo ?? yMin, yMin);
            let b = Math.max(hi ?? 1, tmax, a + 1e-9);
            // A flat series (all zero while idle) gets a unit span, not
            // ticks of 1e-9 that all read "0".
            if (b - a < 1e-6) b = a + 1;
            b = Math.min(b, yCap);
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
          fill: s.fill ? `color-mix(in srgb, ${s.color} 14%, transparent)` : undefined,
          points: { show: false },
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
      legend: { show: false },
      hooks: {
        draw: [drawOverlay],
        setCursor: [
          (u) => {
            const i = u.cursor.idx;
            hover = i ?? null;
            hoverT = i == null ? null : (u.data[0][i] ?? null);
          },
        ],
        setSelect: [
          (u) => {
            const s = u.select;
            const mine = dragging;
            dragging = false;
            if (mine && s.width > 4) {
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
    plot.over.addEventListener('mousedown', () => (dragging = true));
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
    if (!hasData) {
      ctx.fillStyle = cssVar('--text-3');
      ctx.font = `${12 * dpr}px ${cssVar('--font')}`;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(empty, left + w / 2, top + h / 2);
      ctx.font = `${10 * dpr}px ${cssVar('--font')}`;
      ctx.textAlign = 'left';
      ctx.textBaseline = 'bottom';
    }
    const ymax = u.scales.y.max ?? Infinity;
    // Off the scale: named in the legend line (never drawn over the
    // trace or over each other).
    const off = thresholds.filter((t) => t.value > ymax).map((t) => t.label);
    if (off.join('\n') !== above.join('\n')) above = off;
    // In scale: a dashed line each; labels of lines closer than a text
    // line are joined into one label (never drawn over each other).
    const lines = thresholds
      .filter((t) => t.value <= ymax)
      .map((t) => ({ t, y: Math.round(u.valToPos(t.value, 'y', true)) + 0.5 }))
      .sort((a, b) => a.y - b.y);
    const groups: { y: number; labels: string[]; color: string }[] = [];
    for (const { t, y } of lines) {
      ctx.strokeStyle = t.color;
      ctx.lineWidth = dpr;
      ctx.setLineDash([5 * dpr, 4 * dpr]);
      ctx.beginPath();
      ctx.moveTo(left, y);
      ctx.lineTo(left + w, y);
      ctx.stroke();
      ctx.setLineDash([]);
      const g = groups.at(-1);
      if (g && y - g.y < 12 * dpr) g.labels.push(t.label);
      else groups.push({ y, labels: [t.label], color: t.color });
    }
    for (const g of groups) {
      ctx.fillStyle = g.color;
      // Above its line, or below it when the line is at the top edge.
      const below = g.y - top < 12 * dpr;
      ctx.textBaseline = below ? 'top' : 'bottom';
      ctx.fillText(g.labels.join(' · '), left + 4 * dpr, below ? g.y + 2 * dpr : g.y - 2 * dpr);
    }
    ctx.restore();
  }

  function data(): uPlot.AlignedData {
    const st = source ?? view.store;
    const [t0, t1] = view.range;
    const i0 = Math.max(0, lowerBound(st.t, t0) - 1);
    const i1 = Math.min(st.t.length, lowerBound(st.t, t1) + 1);
    const cols = series.map((s) => st.cols.get(s.id) ?? []);
    const buckets = Math.max(50, Math.floor(width / 2));
    const out = decimate(st.t, cols, i0, i1, buckets);
    hasData = out.slice(1).some((c) => (c as (number | null)[]).some((v) => v != null));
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
    // uPlot moves the cursor onto the new data itself and fires the
    // setCursor hook (which sets the hovered index): nothing to do here.
  }

  // Rebuilt only when the key changes: build and the first update read
  // the range and the store, which must not become dependencies (that
  // rebuilt every chart on every tick and lost the hover).
  $effect(() => {
    void key;
    untrack(() => {
      build();
      update();
    });
  });

  $effect(() => {
    void view.tick;
    void view.range;
    update();
  });

  $effect(() => {
    // The plot follows its box both ways (the box's size never depends
    // on the plot's: the canvas is laid out over it).
    const ro = new ResizeObserver(() => {
      const w = Math.max(120, Math.floor(host.clientWidth));
      const h = height ?? Math.max(minHeight, Math.floor(host.clientHeight));
      if (w !== width || h !== plotH) {
        width = w;
        plotH = h;
        plot?.setSize({ width, height: plotH });
        update();
      }
    });
    ro.observe(host);
    return () => ro.disconnect();
  });

  onDestroy(() => plot?.destroy());
</script>

<figure class="chart" aria-label={label}>
  <figcaption title={label}>{label}{unit ? ` (${unit})` : ''}</figcaption>
  <div bind:this={host} class="plot" class:fixed={height != null} style:--min-h={`${minHeight}px`} style:height={height != null ? `${height}px` : null}></div>
  <div class="legend" class:hovering={hover != null}>
    <span class="lt num">{hover != null ? clock(hoverT) : 'now'}</span>
    {#each legend as { s, v } (s.id)}
      {#if !s.quiet}
        <span class="li">
          <i class="mk" class:dashed={!!s.dash} style:--c={s.color} aria-hidden="true"></i>{s.label}
          <b class="num">{fmtV(v)}</b>{#if unit && v != null}<small>{unit}</small>{/if}
        </span>
      {/if}
    {/each}
    {#each above as a (a)}
      <span class="li above" data-testid="chart-above">{a} ↑</span>
    {/each}
  </div>
</figure>

<style>
  .chart {
    margin: 0;
    min-width: 0;
    min-height: 0;
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
  }
  figcaption {
    font-size: var(--f-sm);
    color: var(--text-2);
    margin-bottom: var(--s1);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    flex: none;
  }
  /* The phone's one column: the caption wraps instead of being cut. */
  @media (max-width: 899px) {
    figcaption {
      white-space: normal;
    }
  }
  .plot {
    width: 100%;
    min-width: 0;
    flex: 1 1 0;
    min-height: var(--min-h, 90px);
    position: relative;
    overflow: hidden;
  }
  .plot.fixed {
    flex: none;
  }
  .plot :global(.uplot) {
    font-family: var(--font);
    position: absolute;
    inset: 0;
    width: 100% !important;
  }
  .legend {
    flex: none;
    display: flex;
    flex-wrap: wrap;
    gap: 2px var(--s3);
    font-size: var(--f-xs);
    color: var(--text-2);
    margin-top: 2px;
    min-height: 1.4em;
  }
  .lt {
    color: var(--text-3);
    min-width: 3.2em;
  }
  .hovering .lt {
    color: var(--accent);
  }
  .li {
    white-space: nowrap;
  }
  .li.above {
    color: var(--text-3);
  }
  .li b {
    color: var(--text);
    font-weight: 600;
    margin-left: 4px;
  }
  .li small {
    color: var(--text-3);
    margin-left: 2px;
  }
  .mk {
    display: inline-block;
    width: 12px;
    height: 0;
    border-top: 2px solid var(--c);
    margin-right: 5px;
    vertical-align: 3px;
  }
  .mk.dashed {
    border-top-style: dashed;
  }
  .plot :global(.u-select) {
    background: color-mix(in srgb, var(--accent) 18%, transparent);
  }
  .plot :global(.u-cursor-x),
  .plot :global(.u-cursor-y) {
    border-color: var(--text-3) !important;
  }
</style>
