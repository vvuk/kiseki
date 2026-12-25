<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Load cell: the raw readings of each cell while it streams
  // (LOAD_CELL_READ, homing and probing approaches), and the force from
  // each approach's tare against the trigger threshold.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import Aside from '../../panels/Aside.svelte';
  import TimeChart, { type SeriesSpec, type Threshold } from '../TimeChart.svelte';
  import { clock, dash } from '../format';
  import { col } from '../store';
  import { serColor, theme } from '../../theme.svelte';

  const cells = $derived(b.hello?.load_cells ?? []);
  const raw = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return cells.map((c, k) => ({ id: col.lc(c.name, 'raw'), label: c.name, color: serColor(k + 1), width: 1.25 }));
  });
  const force = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return cells.map((c, k) => ({ id: col.lc(c.name, 'force'), label: c.name, color: serColor(k + 1), width: 1.25 }));
  });
  const thresholds = $derived.by((): Threshold[] =>
    cells.flatMap((c) => {
      const name = cells.length > 1 ? `${c.name} ` : '';
      const up = { value: c.threshold, label: `${name}threshold ${c.threshold}`, color: b.c.warn };
      const down = { value: -c.threshold, label: `${name}threshold -${c.threshold}`, color: b.c.warn };
      return c.direction === 'positive' ? [up] : c.direction === 'negative' ? [down] : [up, down];
    }),
  );
  /** Per cell: the newest reading at or before the shown end, and the
   *  tare in force for it (none outside an approach). */
  const now = $derived.by(() => {
    void view.tick;
    const st = view.store;
    const end = view.range[1];
    return cells.map((c) => {
      const t = st.lc.t;
      const r = st.lc.cols.get(col.lc(c.name, 'raw')) ?? [];
      let i = t.length - 1;
      while (i >= 0 && (t[i] > end || r[i] == null)) i--;
      const tare = i >= 0 ? st.lcTareAt(c.name, t[i]) : null;
      return { c, v: i >= 0 ? r[i] : null, at: i >= 0 ? t[i] : null, tare };
    });
  });
  const marks = $derived.by(() => {
    void view.tick;
    const [a, e] = view.range;
    return view.store.lcMarks.filter((m) => m.t_s >= a && m.t_s <= e).slice(-6).reverse();
  });
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    {#if !cells.length}
      <p class="note" data-testid="lc-none">This printer has no load cell.</p>
    {:else}
      <Aside><span class="mon-aside">
        <span class="stats">
          {#each now as x (x.c.name)}
            <span class="pair">{x.c.name} <b class="num fig counts">{x.v ?? dash}</b>{#if x.tare != null} tare <b class="num fig counts">{x.tare}</b>{/if}{#if x.at != null} at {clock(x.at)}{/if}</span>
          {/each}
          {#if view.store.lcLost}<span class="pair warnText">lost <b class="num">{view.store.lcLost}</b></span>{/if}
          {#if view.store.lcMarksLost}<span class="pair warnText">marks lost <b class="num">{view.store.lcMarksLost}</b></span>{/if}
        </span>
      </span></Aside>
      {#key view.epoch}
        <div class="charts">
          <TimeChart
            {view}
            source={view.store.lc}
            label="Raw counts"
            series={raw}
            unit=""
            yMin={Infinity}
            empty="No readings in this window: a cell streams during LOAD_CELL_READ, homing and probing"
          />
          <TimeChart
            {view}
            source={view.store.lc}
            label="Raw counts from the approach's tare (amber: the trigger threshold, which the device compares with its filtered counts)"
            series={force}
            {thresholds}
            thresholdsInScale={false}
            unit=""
            yMin={Infinity}
            empty="No approach in this window"
          />
        </div>
      {/key}
      {#if marks.length}
        <ul class="marks" data-testid="lc-marks">
          {#each marks as m (`${m.cell}${m.t_s}${m.kind}`)}
            <li><span class="num">{clock(m.t_s)}</span> {cells.length > 1 ? `${m.cell}: ` : ''}{m.kind === 'tare' ? `tare ${m.counts}` : m.kind}</li>
          {/each}
        </ul>
      {/if}
    {/if}
  </Gate>
</div>

<style>
  .marks {
    list-style: none;
    margin: 0.25rem 0 0;
    padding: 0;
    font-size: 0.8rem;
    color: var(--text-2);
  }
  .note {
    color: var(--text-2);
  }
</style>
