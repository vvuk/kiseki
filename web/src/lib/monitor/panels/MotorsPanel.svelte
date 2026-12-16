<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Step rate per motor (1 s mean, signed by direction).
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import TimeChart, { type SeriesSpec } from '../TimeChart.svelte';
  import { col } from '../store';
  import { serColor, theme } from '../../theme.svelte';

  const series = $derived.by((): SeriesSpec[] => {
    void theme.version;
    let n = 0;
    return b.shown.flatMap(({ d, i }) => d.motors.map((m, j) => ({ id: col.motor(i, j, 'sps'), label: m.name, color: serColor(n++), k: 1e-3 })));
  });
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    {#key view.epoch}
      <TimeChart {view} label="Step rate per motor (1 s mean, signed by direction)" {series} unit="k steps/s" digits={1} yMin={0} empty="No steps in this window" />
    {/key}
  </Gate>
</div>
