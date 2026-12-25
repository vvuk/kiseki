<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Motion: toolhead speed, segments sent per second with each link's
  // use, planned ahead against the lookahead, merged share.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import Aside from '../../panels/Aside.svelte';
  import TimeChart, { type SeriesSpec, type Threshold } from '../TimeChart.svelte';
  import { dash, pct, si } from '../format';
  import { col } from '../store';
  import { devColor, theme } from '../../theme.svelte';

  const segSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return b.movers.map(({ d, i }) => ({ id: col.dev(i, 'segps'), label: d.name, color: devColor(i) }));
  });
  const segLimits = $derived<Threshold[]>(
    b.movers.filter(({ d }) => d.seg_rate_link_per_s != null).map(({ d, i }) => ({ value: d.seg_rate_link_per_s!, label: `${d.name} link limit ${si(d.seg_rate_link_per_s)}/s`, color: devColor(i) })),
  );
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    {@const hello = b.hello!}
    <Aside><span class="mon-aside">
      <span class="stats">
        <span class="pair">merged <b class="num fig">{pct(b.last?.motion.merged_share, 1)}</b></span>
        <span class="pair">window <b class="num fig">{b.last?.motion.window ?? dash}</b> moves</span>
        <span class="pair">pending <b class="num fig">{b.last?.motion.pending ?? dash}</b></span>
        <span class="pair">moves <b class="num fig">{b.last?.motion.moves ?? dash}</b></span>
      </span>
    </span></Aside>
    {#key view.epoch}
      <div class="charts four">
        <TimeChart {view} label="Toolhead speed" series={[{ id: col.speed, label: 'speed', color: b.c.text2, width: 1.25, fill: true }]} unit="mm/s" />
        <div class="stack">
          <TimeChart {view} label="Segments sent per second (1 s mean)" series={segSeries} thresholds={segLimits} thresholdsInScale={false} unit="/s" />
          <div class="gauges">
            {#each b.movers as { d, i } (i)}
              {@const lim = d.seg_rate_link_per_s}
              {@const r = b.latest(col.dev(i, 'segps'))}
              {@const u = lim && r != null ? r / lim : null}
              <div class="gauge" title="{d.name}: {si(r)}/s of the {d.link} link's {si(lim)}/s">
                <span class="gname"><span class="sw" style:--c={`var(--dev-${i % 6})`} aria-hidden="true"></span>{d.name} link use</span>
                <span class="track"><span class="fill" class:warn={(u ?? 0) > 0.7} style:width="{Math.min(1, u ?? 0) * 100}%" style:--c={`var(--dev-${i % 6})`}></span></span>
                <span class="num v">{u == null ? dash : pct(u, u < 0.1 ? 1 : 0)}</span>
              </div>
            {/each}
          </div>
        </div>
        <TimeChart
          {view}
          label="Planned ahead of the devices"
          series={[{ id: col.ahead, label: 'ahead', color: b.c.text2, width: 1.25, fill: true }]}
          thresholds={[{ value: hello.max_planned_ahead_s, label: `lookahead ${hello.max_planned_ahead_s} s`, color: b.c.text3 }]}
          unit="s"
          digits={2}
        />
        <TimeChart {view} label="Pieces merged into longer segments" series={[{ id: col.merged, label: 'merged', color: b.c.text2, k: 100, width: 1.25, fill: true }]} unit="%" yMax={100} digits={1} />
      </div>
    {/key}
  </Gate>
</div>
