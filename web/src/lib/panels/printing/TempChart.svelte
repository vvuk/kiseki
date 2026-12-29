<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The Temperatures panel's chart (uPlot; loaded on demand; without
     axes in the basic view): each heater's temperature as a line in its
     colour, its target dashed in the same colour, each sensor a thinner
     line; behind them each fan's duty, muted, on a 0..100 % scale of its
     own (the right axis); the last `span` seconds of the page's record (`HeatHistory`),
     clock time on the x axis. Series in `hidden` are not drawn.
     Hovering shows the time and every value drawn beside the cursor, a
     heater's as "now / target" while it has a target. -->
<script lang="ts">
  import uPlot from 'uplot';
  import 'uplot/dist/uPlot.min.css';
  import { onDestroy, untrack } from 'svelte';
  import { cssVar, theme } from '../../theme.svelte';
  import { dash } from '../../monitor/format';
  import { lowerBound } from '../../monitor/decimate';
  import { trackKey, trackLabel, type HeatHistory, type Track } from './heat-history.svelte';

  let {
    history,
    tracks,
    span,
    hidden,
    height,
    compact = false,
  }: {
    history: HeatHistory;
    /** The series with their colour (a CSS colour or `var(--…)`). */
    tracks: { track: Track; color: string }[];
    /** Seconds back from now. */
    span: number;
    hidden: string[];
    height: number;
    /** No axes (the basic view's small chart). */
    compact?: boolean;
  } = $props();

  let host: HTMLDivElement;
  let width = $state(300);
  let plot: uPlot | null = null;

  const shown = $derived(tracks.filter((s) => !hidden.includes(trackKey(s.track))));
  // Drawn in this order: the fans first, behind the temperatures.
  const isFan = (s: { track: Track }) => s.track.kind === 'fan';
  const drawn = $derived([...shown.filter(isFan), ...shown.filter((s) => !isFan(s))]);
  const resolve = (c: string) => (c.startsWith('var(') ? cssVar(c.slice(4, -1).trim()) : c);

  function data(): uPlot.AlignedData {
    const t = history.t;
    const from = lowerBound(t, Date.now() / 1000 - span);
    const xs = t.slice(from);
    return [xs, ...drawn.map((s) => (history.cols.get(trackKey(s.track)) ?? []).slice(from))] as uPlot.AlignedData;
  }

  /** Under the cursor: the time, the values (as `drawn`), and the
   *  cursor's place in the viewport. */
  let hover = $state.raw<{ t: number; v: (number | null)[]; x: number; y: number } | null>(null);
  let tipW = $state(0);
  let tipH = $state(0);
  function onCursor(u: uPlot) {
    const { idx, left = -1, top = -1 } = u.cursor;
    if (idx == null || left < 0 || u.data[0][idx] == null) {
      hover = null;
      return;
    }
    const r = u.over.getBoundingClientRect();
    hover = { t: u.data[0][idx], v: u.data.slice(1).map((c) => c[idx] ?? null), x: r.left + left, y: r.top + top };
  }
  const readout = $derived.by(() => {
    const h = hover;
    if (!h) return null;
    const targets = new Map(drawn.flatMap((s, i) => (s.track.field === 'target' ? [[s.track.name, h.v[i]] as const] : [])));
    const rows = drawn
      .map((s, i) => ({ s, v: h.v[i] ?? null, fan: isFan(s), target: s.track.kind === 'heater' ? (targets.get(s.track.name) ?? 0) : 0 }))
      .filter((r) => r.s.track.field !== 'target');
    // Right of the cursor, or left of it where the window ends.
    const x = h.x + 14 + tipW > window.innerWidth - 4 ? h.x - 14 - tipW : h.x + 14;
    const y = Math.min(h.y - tipH / 2, window.innerHeight - tipH - 4);
    return {
      time: new Date(h.t * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' }),
      rows: [...rows.filter((r) => !r.fan), ...rows.filter((r) => r.fan)],
      x: Math.max(4, x),
      y: Math.max(4, y),
    };
  });
  const text = (v: number | null, fan: boolean, target: number) =>
    fan ? (v == null ? dash : `${Math.round(v)}%`) : target > 0 ? `${v == null ? dash : v.toFixed(1)} / ${target.toFixed(1)}°` : v == null ? dash : `${v.toFixed(1)}°`;
  /** Into the top layer: the panel and the chart clip what overflows. */
  function topLayer(el: HTMLElement) {
    el.showPopover?.();
  }

  // A browser without a 2D canvas (or the test environment) gets no chart
  // rather than an error from uPlot's drawing.
  let canDraw: boolean | null = null;
  const drawable = () => (canDraw ??= document.createElement('canvas').getContext?.('2d') != null);

  function build() {
    plot?.destroy();
    plot = null;
    hover = null;
    if (!host || !drawable()) return;
    const axis = cssVar('--text-3');
    const grid = cssVar('--grid');
    const font = `11px ${cssVar('--font')}`;
    const opts: uPlot.Options = {
      width: Math.max(120, width),
      height: Math.max(60, height),
      pxAlign: 0,
      legend: { show: false },
      cursor: { drag: { x: false, y: false }, points: { size: 6 } },
      hooks: { setCursor: [onCursor] },
      scales: {
        x: { time: true },
        y: {
          range: (_u, lo, hi) => {
            const a = Math.min(0, lo ?? 0);
            const b = Math.max(hi ?? 50, 50);
            return [a, b + (b - a) * 0.08];
          },
        },
        // The same headroom above 100 % as above the temperatures.
        fan: { range: () => [0, 108] },
      },
      axes: compact
        ? [{ show: false }, { show: false }]
        : [
        {
          stroke: axis,
          font,
          grid: { stroke: grid, width: 1 },
          ticks: { show: false },
          size: 24,
          space: 60,
          values: (_u, v) => v.map((x) => new Date(x * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })),
        },
        { stroke: axis, font, grid: { stroke: grid, width: 1 }, ticks: { show: false }, size: 38, values: (_u, v) => v.map((x) => `${x}°`) },
        ...(drawn.some(isFan)
          ? [{ scale: 'fan', side: 1 as const, stroke: axis, font, grid: { show: false }, ticks: { show: false }, size: 42, splits: () => [0, 25, 50, 75, 100], values: (_u: uPlot, v: number[]) => v.map((x) => `${x}%`) }]
          : []),
          ],
      series: [
        {},
        ...drawn.map((s): uPlot.Series => isFan(s) ? {
          label: trackKey(s.track),
          scale: 'fan',
          stroke: `color-mix(in srgb, ${resolve(s.color)} 45%, transparent)`,
          fill: `color-mix(in srgb, ${resolve(s.color)} 8%, transparent)`,
          width: 1,
          spanGaps: false,
          points: { show: false },
        } : {
          label: trackKey(s.track),
          stroke: resolve(s.color),
          width: s.track.field === 'target' ? 1.25 : s.track.kind === 'sensor' ? 1.25 : 2,
          dash: s.track.field === 'target' ? [5, 4] : undefined,
          spanGaps: false,
          points: { show: false },
        }),
      ],
    };
    plot = new uPlot(opts, data(), host);
  }

  // Rebuild on a change of the series, the scheme, the height; new data
  // otherwise only moves the lines.
  const key = $derived(JSON.stringify([shown.map((s) => [trackKey(s.track), s.color]), theme.version, height]));
  $effect(() => {
    void key;
    untrack(build);
  });
  $effect(() => {
    void history.version;
    void span;
    untrack(() => plot?.setData(data()));
  });
  $effect(() => {
    const w = width;
    untrack(() => plot?.setSize({ width: Math.max(120, w), height: Math.max(60, height) }));
  });
  onDestroy(() => plot?.destroy());
</script>

<div class="chart" bind:this={host} bind:clientWidth={width} data-testid="temp-chart"></div>

{#if readout}
  <div class="tip" popover="manual" role="tooltip" use:topLayer bind:offsetWidth={tipW} bind:offsetHeight={tipH} style:left={`${readout.x}px`} style:top={`${readout.y}px`} data-testid="temp-readout">
    <div class="time">{readout.time}</div>
    {#each readout.rows as { s, v, fan, target } (trackKey(s.track))}
      <div class="val" class:fan>
        <i style:background={s.color}></i><span class="name">{trackLabel(s.track)}</span><b>{text(v, fan, target)}</b>
      </div>
    {/each}
  </div>
{/if}

<style>
  .chart {
    width: 100%;
    min-width: 0;
    border-radius: 6px;
    background: var(--bg);
    border: 1px solid var(--grid);
    overflow: hidden;
  }
  .chart :global(.u-wrap) {
    margin: 0 auto;
  }
  .tip {
    position: fixed;
    inset: auto;
    margin: 0;
    padding: 6px 10px;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface);
    color: var(--text);
    box-shadow: var(--shadow-pop);
    font: 500 var(--f-sm) var(--font);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
    pointer-events: none;
  }
  .time {
    color: var(--text-3);
  }
  .val {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .val i {
    width: 9px;
    height: 9px;
    border-radius: 2px;
  }
  .val b {
    margin-left: auto;
    padding-left: 12px;
    font-weight: 600;
  }
  .val.fan {
    color: var(--text-2);
  }
  .val.fan i {
    opacity: 0.45;
  }
</style>
