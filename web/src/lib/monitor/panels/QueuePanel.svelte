<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Queue health: the least motion queued per interval per device, dashed
  // the least since the run started, the guarantee as a line (devices
  // without motors have no queue and are left out); per device
  // now / least / time below the guarantee in the header and, whole
  // (the header drops items that do not fit), below the chart.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import Aside from '../../panels/Aside.svelte';
  import TimeChart, { type SeriesSpec, type Threshold } from '../TimeChart.svelte';
  import { fmt, ms } from '../format';
  import { col } from '../store';
  import { devColor, theme } from '../../theme.svelte';

  const series = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return b.movers.flatMap(({ d, i }) => [
      { id: col.dev(i, 'qmin'), label: d.name, color: devColor(i), k: 1e3, width: 1.75 },
      { id: col.dev(i, 'runmin'), label: `${d.name} least`, color: devColor(i), k: 1e3, dash: [3, 3], width: 1, quiet: true },
    ]);
  });
  const guarantee = $derived<Threshold[]>(b.hello ? [{ value: b.hello.min_queue_time_s * 1e3, label: `guarantee ${ms(b.hello.min_queue_time_s)}`, color: b.c.warn }] : []);
</script>

{#snippet figures()}
  <span class="stats">
    {#each b.movers as { d, i } (i)}
      {@const s = b.last?.devices[i]}
      <span class="pair-group" style:--c={`var(--dev-${i % 6})`}>
        <span class="sw" aria-hidden="true"></span><span class="gname">{d.name}</span>
        <span class="pair">now <b class="num fig">{s?.queued_s == null ? 'idle' : ms(s.queued_s)}</b></span>
        <span class="pair">least <b class="num fig" class:warnText={s?.min_queued_s != null && s.min_queued_s < b.hello!.min_queue_time_s}>{ms(s?.min_queued_s)}</b></span>
        <span class="pair">below {ms(b.hello!.min_queue_time_s)} for <b class="num fig" class:faultText={(s?.below_guarantee_s ?? 0) > 0}>{fmt(s?.below_guarantee_s, 2, 's')}</b></span>
      </span>
    {/each}
  </span>
{/snippet}

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    {@const hello = b.hello!}
    <Aside><span class="mon-aside">{@render figures()}</span></Aside>
    {#key view.epoch}
      <TimeChart {view} label="Motion queued on the device, least per interval (dashed: least since the run started)" {series} thresholds={guarantee} unit="ms" minHeight={110} yCap={Math.max(hello.min_queue_time_s * 6, hello.max_planned_ahead_s * 1.25) * 1e3} empty="No motion queued (idle or heating)" />
    {/key}
    <!-- The figures also here: the header drops whole items when narrow. -->
    <p class="qfig" data-testid="queue-figures">{@render figures()}</p>
  </Gate>
</div>

<style>
  .qfig {
    margin: 0;
    flex: none;
    font-size: var(--f-xs);
    color: var(--text-2);
  }
</style>
