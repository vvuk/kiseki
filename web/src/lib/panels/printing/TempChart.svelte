<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The Temperatures panel's chart (uPlot; loaded on demand; without
     axes in the basic view): each heater's temperature as a line in its
     colour, its target dashed in the same colour, each sensor a thinner
     line; the last `span` seconds of the page's record (`HeatHistory`),
     clock time on the x axis. Series in `hidden` are not drawn. -->
<script lang="ts">
  import uPlot from 'uplot';
  import 'uplot/dist/uPlot.min.css';
  import { onDestroy, untrack } from 'svelte';
  import { cssVar, theme } from '../../theme.svelte';
  import { lowerBound } from '../../monitor/decimate';
  import { trackKey, type HeatHistory, type Track } from './heat-history.svelte';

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
  const resolve = (c: string) => (c.startsWith('var(') ? cssVar(c.slice(4, -1).trim()) : c);

  function data(): uPlot.AlignedData {
    const t = history.t;
    const from = lowerBound(t, Date.now() / 1000 - span);
    const xs = t.slice(from);
    return [xs, ...shown.map((s) => (history.cols.get(trackKey(s.track)) ?? []).slice(from))] as uPlot.AlignedData;
  }

  // A browser without a 2D canvas (or the test environment) gets no chart
  // rather than an error from uPlot's drawing.
  let canDraw: boolean | null = null;
  const drawable = () => (canDraw ??= document.createElement('canvas').getContext?.('2d') != null);

  function build() {
    plot?.destroy();
    plot = null;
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
      scales: {
        x: { time: true },
        y: {
          range: (_u, lo, hi) => {
            const a = Math.min(0, lo ?? 0);
            const b = Math.max(hi ?? 50, 50);
            return [a, b + (b - a) * 0.08];
          },
        },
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
          ],
      series: [
        {},
        ...shown.map((s) => ({
          label: trackKey(s.track),
          stroke: resolve(s.color),
          width: s.track.field === 'target' ? 1.25 : s.track.kind === 'sensor' ? 1.25 : 2,
          dash: s.track.field === 'target' ? [5, 4] : undefined,
          spanGaps: false,
          points: { show: false },
        })),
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
</style>
