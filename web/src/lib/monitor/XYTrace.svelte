<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The recent toolhead path in XY: printing moves coloured by speed,
  // travel (no extrusion between two samples) thin and dashed.
  import { cssVar, theme } from '../theme.svelte';
  import { lowerBound } from './decimate';
  import { fmt } from './format';
  import { col } from './store';
  import type { MonitorView } from './view.svelte';

  let { view, seconds = 30 }: { view: MonitorView; seconds?: number } = $props();
  let canvas: HTMLCanvasElement;
  let wrap: HTMLDivElement;
  let vmax = $state(0);

  const pos = $derived.by(() => {
    void view.tick;
    return view.snap?.motion.toolhead_mm ?? [null, null, null];
  });

  function ramp(): string[] {
    return [0, 1, 2, 3, 4].map((i) => cssVar(`--ramp-${i}`));
  }

  function draw(): void {
    if (!canvas || !wrap) return;
    const dpr = devicePixelRatio || 1;
    // Square, as large as the panel's body allows (its box never depends
    // on the canvas: the canvas is laid out over it).
    const w = Math.max(80, Math.min(wrap.clientWidth, wrap.clientHeight || wrap.clientWidth));
    const h = w;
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
    const X = st.cols.get(col.x);
    const Y = st.cols.get(col.y);
    const V = st.cols.get(col.speed);
    const E = st.cols.get(col.ext);
    if (!X || !Y || !V || !st.t.length) return;
    const t1 = view.range[1];
    const i1 = Math.min(st.t.length, lowerBound(st.t, t1) + 1);
    const i0 = lowerBound(st.t, st.t[i1 - 1] - seconds);
    let x0 = Infinity, x1 = -Infinity, y0 = Infinity, y1 = -Infinity, vm = 1;
    for (let i = i0; i < i1; i++) {
      const x = X[i], y = Y[i];
      if (x == null || y == null) continue;
      x0 = Math.min(x0, x); x1 = Math.max(x1, x);
      y0 = Math.min(y0, y); y1 = Math.max(y1, y);
      vm = Math.max(vm, V[i] ?? 0);
    }
    vmax = vm;
    const grid = cssVar('--grid');
    const axis = cssVar('--text-3');
    if (x0 === Infinity) {
      ctx.fillStyle = axis;
      ctx.font = `12px ${cssVar('--font')}`;
      ctx.fillText('No position yet (axes not homed)', 12, 24);
      return;
    }
    // Equal aspect, at least 20 mm across, padded.
    const span = Math.max(20, x1 - x0, y1 - y0) * 1.1;
    const cx = (x0 + x1) / 2, cy = (y0 + y1) / 2;
    const pad = 22;
    const s = Math.min(w - 2 * pad, h - 2 * pad) / span;
    const px = (x: number) => w / 2 + (x - cx) * s;
    const py = (y: number) => h / 2 - (y - cy) * s;
    // Grid every 10/50 mm.
    const step = span > 150 ? 50 : span > 60 ? 20 : 10;
    ctx.strokeStyle = grid;
    ctx.lineWidth = 1;
    ctx.fillStyle = axis;
    ctx.font = `10px ${cssVar('--font')}`;
    for (let g = Math.ceil((cx - span / 2) / step) * step; g <= cx + span / 2; g += step) {
      ctx.beginPath(); ctx.moveTo(px(g) + 0.5, 0); ctx.lineTo(px(g) + 0.5, h); ctx.stroke();
      ctx.fillText(String(g), px(g) + 3, h - 4);
    }
    for (let g = Math.ceil((cy - span / 2) / step) * step; g <= cy + span / 2; g += step) {
      ctx.beginPath(); ctx.moveTo(0, py(g) + 0.5); ctx.lineTo(w, py(g) + 0.5); ctx.stroke();
      ctx.fillText(String(g), 3, py(g) - 3);
    }
    const r = ramp();
    const travelC = cssVar('--text-3');
    ctx.lineWidth = 1.6;
    ctx.lineCap = 'round';
    let px0: number | null = null, py0: number | null = null;
    for (let i = i0; i < i1; i++) {
      const x = X[i], y = Y[i];
      if (x == null || y == null) { px0 = null; continue; }
      const a = px(x), b = py(y);
      if (px0 !== null && py0 !== null) {
        const age = 0.35 + 0.65 * ((i - i0) / Math.max(1, i1 - i0));
        const e1 = E?.[i], e0 = E?.[i - 1];
        const travel = e1 != null && e0 != null && e1 - e0 <= 1e-6;
        if (travel) {
          ctx.strokeStyle = travelC;
          ctx.globalAlpha = 0.5 * age;
          ctx.lineWidth = 1;
          ctx.setLineDash([3, 4]);
        } else {
          const v = Math.max(0, Math.min(0.999, (V[i] ?? 0) / vm));
          ctx.strokeStyle = r[Math.floor(v * r.length)];
          ctx.globalAlpha = age;
          ctx.lineWidth = 1.8;
          ctx.setLineDash([]);
        }
        ctx.beginPath(); ctx.moveTo(px0, py0); ctx.lineTo(a, b); ctx.stroke();
      }
      px0 = a; py0 = b;
    }
    ctx.globalAlpha = 1;
    ctx.setLineDash([]);
    if (px0 !== null && py0 !== null) {
      ctx.fillStyle = cssVar('--text');
      ctx.beginPath(); ctx.arc(px0, py0, 4, 0, Math.PI * 2); ctx.fill();
    }
  }

  $effect(() => {
    void view.tick;
    void view.range;
    void theme.version;
    draw();
  });
  $effect(() => {
    const ro = new ResizeObserver(() => draw());
    ro.observe(wrap);
    return () => ro.disconnect();
  });
</script>

<div class="xy">
  <div bind:this={wrap} class="canvas" role="img" aria-label="Toolhead path in XY over the last {seconds} seconds">
    <canvas bind:this={canvas}></canvas>
  </div>
  <div class="foot">
    <span class="num">X {fmt(pos[0], 1)} · Y {fmt(pos[1], 1)} · Z {fmt(pos[2], 2)} mm</span>
    <span class="scale">
      <span>0</span>
      <span class="ramp" aria-hidden="true"></span>
      <span class="num">{fmt(vmax, 0)} mm/s</span>
    </span>
  </div>
  <p class="note">Last {seconds} s of the path, grid in mm; dashed: travel (no extrusion). The view fits the path (the stream has no bed size yet).</p>
</div>

<style>
  .xy {
    flex: 1 1 auto;
    min-height: 0;
    display: flex;
    flex-direction: column;
  }
  .canvas {
    width: 100%;
    flex: 1 1 0;
    min-height: 120px;
    position: relative;
  }
  canvas {
    display: block;
    position: absolute;
    left: 50%;
    top: 0;
    transform: translateX(-50%);
    border-radius: 6px;
    background: var(--surface-2);
  }
  .foot {
    flex: none;
    display: flex;
    justify-content: space-between;
    flex-wrap: wrap;
    gap: var(--s2);
    margin-top: var(--s2);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .scale {
    display: inline-flex;
    align-items: center;
    gap: var(--s1);
  }
  .ramp {
    width: 72px;
    height: 8px;
    border-radius: 4px;
    background: linear-gradient(90deg, var(--ramp-0), var(--ramp-1), var(--ramp-2), var(--ramp-3), var(--ramp-4));
  }
  .note {
    flex: none;
    margin: var(--s1) 0 0;
    font-size: var(--f-xs);
    color: var(--text-3);
  }
</style>
