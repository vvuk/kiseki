<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // One axis's frequency response (uPlot): the measured gain, the
  // predicted gain after each candidate, the coherence on its own axis and
  // the fitted modes as labelled lines. The legend is a list under the
  // chart, so nothing is told by colour alone.
  import uPlot from 'uplot';
  import 'uplot/dist/uPlot.min.css';
  import { onDestroy, onMount } from 'svelte';
  import { cssVar, theme } from '../theme.svelte';
  import type { PlotModel } from './resonance-plot';

  let { model, label, height = 260 }: { model: PlotModel; label: string; height?: number } = $props();

  let host: HTMLDivElement;
  let plot: uPlot | null = null;
  let ro: ResizeObserver | null = null;

  function build(): void {
    plot?.destroy();
    const axis = cssVar('--text-3');
    const grid = cssVar('--grid');
    const font = `11px ${cssVar('--font')}`;
    const width = Math.max(280, host.clientWidth || 600);
    const opts: uPlot.Options = {
      width,
      height,
      scales: { x: { time: false }, gain: { auto: true }, coherence: { range: [0, 1.05] } },
      series: [
        { label: 'Hz' },
        ...model.series.map((s) => ({
          label: s.label,
          scale: s.scale,
          stroke: cssVar(s.color),
          width: s.width ?? 1.5,
          dash: s.dash,
          points: { show: false },
          spanGaps: false,
        })),
      ],
      axes: [
        { stroke: axis, font, grid: { stroke: grid, width: 1 }, ticks: { stroke: grid, width: 1, size: 4 }, label: 'Hz', labelFont: font },
        { scale: 'gain', stroke: axis, font, grid: { stroke: grid, width: 1 }, ticks: { show: false }, label: 'gain', labelFont: font },
        { scale: 'coherence', side: 1, stroke: axis, font, grid: { show: false }, ticks: { show: false }, label: 'coherence', labelFont: font },
      ],
      legend: { show: false },
      cursor: { drag: { x: false, y: false } },
      hooks: { draw: [marks] },
    };
    plot = new uPlot(opts, model.data as uPlot.AlignedData, host);
  }

  /** The fitted modes: a dashed vertical line with its frequency. */
  function marks(u: uPlot): void {
    const ctx = u.ctx;
    const { top, height: h } = u.bbox;
    const dpr = devicePixelRatio || 1;
    ctx.save();
    ctx.strokeStyle = cssVar('--text-2');
    ctx.fillStyle = cssVar('--text-2');
    ctx.lineWidth = dpr;
    ctx.font = `${10 * dpr}px ${cssVar('--font')}`;
    ctx.textBaseline = 'top';
    for (const m of model.marks) {
      const x = Math.round(u.valToPos(m.frequency, 'x', true)) + 0.5;
      ctx.setLineDash([4 * dpr, 3 * dpr]);
      ctx.beginPath();
      ctx.moveTo(x, top);
      ctx.lineTo(x, top + h);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.fillText(m.label, x + 3 * dpr, top + 2 * dpr);
    }
    ctx.restore();
  }

  onMount(() => {
    if (typeof ResizeObserver === 'function') {
      ro = new ResizeObserver(() => plot?.setSize({ width: Math.max(280, host.clientWidth), height }));
      ro.observe(host);
    }
  });
  $effect(() => {
    // Build, and rebuild for a new result or a colour scheme change.
    void model;
    void theme.version;
    build();
  });
  onDestroy(() => {
    ro?.disconnect();
    plot?.destroy();
  });
</script>

<figure class="plot">
  <div bind:this={host} role="img" aria-label={label}></div>
  <figcaption>
    <ul class="legend">
      {#each model.series as s (s.label)}
        <li><span class="swatch" class:dashed={!!s.dash} style:border-color={`var(${s.color})`}></span>{s.label}{s.scale === 'coherence' ? ' (right axis, 0 to 1)' : ''}</li>
      {/each}
      {#if model.marks.length}<li><span class="swatch dashed mode"></span>fitted resonance{model.marks.length > 1 ? 's' : ''}: {model.marks.map((m) => m.label).join(', ')}</li>{/if}
    </ul>
    {#if model.unused}<p class="muted">Not used in the fit (coherence too low): {model.unusedAt} ({model.unused} of {model.data[0].length} points).</p>{/if}
  </figcaption>
</figure>

<style>
  .plot {
    margin: 0;
  }
  .legend {
    list-style: none;
    margin: var(--s2) 0 0;
    padding: 0;
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s4);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .swatch {
    display: inline-block;
    width: 18px;
    height: 0;
    border-top: 2px solid;
    margin-right: var(--s1);
    vertical-align: middle;
  }
  .swatch.dashed {
    border-top-style: dashed;
  }
  .swatch.mode {
    border-color: var(--text-2);
  }
  .muted {
    color: var(--text-3);
    font-size: var(--f-sm);
    margin: var(--s1) 0 0;
  }
</style>
