<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The telemetry tap's cost on the host: the machine lock held per
  // snapshot against the 500 µs budget of hardware test 141.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import Aside from '../../panels/Aside.svelte';
  import TimeChart from '../TimeChart.svelte';
  import { dash, fmt } from '../format';
  import { col } from '../store';
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    <Aside><span class="mon-aside">
      <span class="stats">
        <span class="pair">last <b class="num fig">{fmt(b.last?.tap.hold_us, 1, 'µs')}</b></span>
        <span class="pair">max <b class="num fig" class:warnText={(b.last?.tap.hold_max_us ?? 0) > 500}>{fmt(b.last?.tap.hold_max_us, 1, 'µs')}</b></span>
        <span class="pair">tap clients <b class="num fig">{b.last?.tap.clients ?? dash}</b></span>
      </span>
    </span></Aside>
    {#key view.epoch}
      <TimeChart
        {view}
        label="Machine lock held by the telemetry tap per snapshot"
        series={[
          { id: col.hold, label: 'hold', color: b.c.text2, width: 1.25, fill: true },
          { id: col.holdMax, label: 'max so far', color: b.c.text3, dash: [3, 3], width: 1 },
        ]}
        thresholds={[{ value: 500, label: 'budget 500 µs (hardware test 141)', color: b.c.warn }]}
        thresholdsInScale={false}
        unit="µs"
        digits={1}
      />
    {/key}
  </Gate>
</div>
