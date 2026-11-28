<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // A small sparkline of one store column over the last `seconds` of the
  // shown range: min/max per pixel column (a dip shows), an optional
  // reference line (a guarantee), drawn in the tile's tone.
  import { cssVar, theme } from '../theme.svelte';
  import { decimate, lowerBound } from './decimate';
  import type { MonitorView } from './view.svelte';

  interface Props {
    view: MonitorView;
    id: string;
    /** Scale applied to the values. */
    k?: number;
    /** Reference value (same units after `k`). */
    ref?: number | null;
    color: string;
    seconds?: number;
    /** Lowest value the scale includes. */
    floor?: number;
  }
  let { view, id, k = 1, ref = null, color, seconds = 60, floor = 0 }: Props = $props();
  let canvas: HTMLCanvasElement;
  let wrap: HTMLDivElement;

  function draw(): void {
    if (!canvas || !wrap) return;
    const dpr = devicePixelRatio || 1;
    const w = Math.max(40, wrap.clientWidth);
    const h = 26;
    if (canvas.width !== Math.round(w * dpr) || canvas.height !== Math.round(h * dpr)) {
      canvas.width = Math.round(w * dpr);
      canvas.height = Math.round(h * dpr);
      canvas.style.width = `${w}px`;
      canvas.style.height = `${h}px`;
    }
    const ctx = canvas.getContext('2d')!;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);
    const st = view.store;
    const c = st.cols.get(id);
    if (!c || !st.t.length) return;
    const t1 = Math.min(view.range[1], st.t[st.t.length - 1]);
    const t0 = t1 - seconds;
    const i0 = Math.max(0, lowerBound(st.t, t0));
    const i1 = Math.min(st.t.length, lowerBound(st.t, t1 + 1e-9));
    const [xs, ys] = decimate(st.t, [c], i0, i1, Math.floor(w / 2));
    let lo = floor;
    let hi = ref != null ? ref * 1.3 : -Infinity;
    for (const v of ys) if (v != null) hi = Math.max(hi, v * k);
    for (const v of ys) if (v != null) lo = Math.min(lo, v * k);
    if (!(hi > lo)) hi = lo + 1;
    const px = (t: number) => ((t - t0) / seconds) * w;
    const py = (v: number) => h - 2 - ((v - lo) / (hi - lo)) * (h - 4);
    if (ref != null) {
      ctx.strokeStyle = cssVar('--warn');
      ctx.globalAlpha = 0.6;
      ctx.setLineDash([3, 3]);
      ctx.lineWidth = 1;
      ctx.beginPath();
      ctx.moveTo(0, Math.round(py(ref)) + 0.5);
      ctx.lineTo(w, Math.round(py(ref)) + 0.5);
      ctx.stroke();
      ctx.setLineDash([]);
      ctx.globalAlpha = 1;
    }
    ctx.strokeStyle = color;
    ctx.fillStyle = color;
    ctx.lineWidth = 1.25;
    ctx.beginPath();
    let open = false;
    let firstX = 0;
    let lastX = 0;
    for (let i = 0; i < xs.length; i++) {
      const v = ys[i];
      if (v == null) continue;
      const x = px(xs[i]);
      const y = py(v * k);
      if (!open) {
        ctx.moveTo(x, y);
        firstX = x;
        open = true;
      } else ctx.lineTo(x, y);
      lastX = x;
    }
    if (!open) return;
    ctx.stroke();
    ctx.lineTo(lastX, h);
    ctx.lineTo(firstX, h);
    ctx.closePath();
    ctx.globalAlpha = 0.12;
    ctx.fill();
    ctx.globalAlpha = 1;
  }

  $effect(() => {
    void view.tick;
    void view.range;
    void theme.version;
    void color;
    draw();
  });
  $effect(() => {
    const ro = new ResizeObserver(() => draw());
    ro.observe(wrap);
    return () => ro.disconnect();
  });
</script>

<div class="spark" bind:this={wrap} aria-hidden="true"><canvas bind:this={canvas}></canvas></div>

<style>
  .spark {
    width: 100%;
    min-width: 0;
  }
  canvas {
    display: block;
  }
</style>
