<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Per-motor segment-queue fill over time (the least fill in each
  // column: a starving moment shows), and the current fill as bars.
  import { cssVar, devColor, theme } from '../theme.svelte';
  import { bucketMin } from './decimate';
  import { col } from './store';
  import type { MonitorView } from './view.svelte';

  /** `row`: the height of one motor's row, px (the panel spreads its rows
   *  over its height). */
  let { view, dev, row = 22 }: { view: MonitorView; dev: number; row?: number } = $props();
  let canvas: HTMLCanvasElement;
  let wrap: HTMLDivElement;

  const info = $derived.by(() => {
    void view.epoch;
    return view.store.hello?.devices[dev];
  });
  const motors = $derived(info?.motors ?? []);
  const now = $derived.by(() => {
    void view.tick;
    const d = view.snap?.devices[dev];
    return { run: d?.queued_s != null, motors: d?.motors ?? [] };
  });

  function draw(): void {
    if (!canvas || !wrap) return;
    const dpr = devicePixelRatio || 1;
    const w = Math.max(100, wrap.clientWidth);
    const h = Math.max(1, motors.length) * row;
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
    const [t0, t1] = view.range;
    const cw = 3;
    const n = Math.floor(w / cw);
    const base = devColor(dev);
    const empty = cssVar('--surface-2');
    motors.forEach((_, j) => {
      const c = st.cols.get(col.motor(dev, j, 'fill'));
      const mins = c ? bucketMin(st.t, c, t0, t1, n) : [];
      for (let b = 0; b < n; b++) {
        const v = mins[b];
        const y = j * row + 1;
        if (v == null) {
          ctx.fillStyle = empty;
          ctx.globalAlpha = 1;
        } else {
          // Few segments queued is normal (segments are long); this is a
          // gauge of segment-queue use, not of starvation (see Queue health).
          ctx.fillStyle = base;
          ctx.globalAlpha = 0.15 + 0.85 * Math.sqrt(v);
        }
        ctx.fillRect(b * cw, y, cw - 0.5, row - 2);
      }
    });
    ctx.globalAlpha = 1;
  }

  $effect(() => {
    void view.tick;
    void view.range;
    void theme.version;
    void motors;
    draw();
  });

  $effect(() => {
    const ro = new ResizeObserver(() => draw());
    ro.observe(wrap);
    return () => ro.disconnect();
  });
</script>

<div class="strip">
  <div class="names">
    {#each motors as m (m.index)}
      <div class="name" style:height="{row}px">{m.name}</div>
    {/each}
  </div>
  <div class="canvas" bind:this={wrap} role="img" aria-label="Segment queue fill over time, {info?.name}">
    <canvas bind:this={canvas}></canvas>
  </div>
  <div class="bars">
    {#each motors as m, j (m.index)}
      {@const o = now.motors[j]?.outstanding ?? null}
      {@const d = info?.queue_depth ?? 0}
      {@const f = o == null || !d ? null : o / d}
      <div class="bar" class:idle={!now.run} style:height="{row}px" title="{m.name}: {o ?? '–'} of {d} segments queued{now.run ? '' : ' (no motion run)'}">
        <span class="track">
          <span
            class="fill"
            style:width="{(f ?? 0) * 100}%"
            style:background={devColor(dev)}
          ></span>
        </span>
        <span class="v num">{o ?? '–'}/{d}</span>
        {#if !now.run}<span class="idle-t">idle</span>{/if}
      </div>
    {/each}
  </div>
</div>

<style>
  .strip {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) 10.5rem;
    gap: var(--s2);
    align-items: start;
  }
  .names,
  .bars {
    display: flex;
    flex-direction: column;
  }
  .name {
    font-size: var(--f-sm);
    color: var(--text-2);
    line-height: 22px;
    white-space: nowrap;
  }
  .canvas {
    min-width: 0;
  }
  canvas {
    display: block;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .track {
    flex: 1;
    height: 8px;
    border-radius: 4px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    border-radius: 4px;
  }
  .v {
    font-size: var(--f-sm);
    color: var(--text);
    width: 3.6em;
    text-align: right;
  }
  .idle .fill {
    opacity: 0.4;
  }
  .idle-t {
    font-size: var(--f-xs);
    color: var(--text-3);
  }
</style>
