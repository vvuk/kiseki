<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Segment queues: per motor the queue's fill over the window.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app, size }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  // The motors' rows spread over the panel's height (22 to 36 px each),
  // so a printer with few motors leaves no empty third.
  const row = $derived.by(() => {
    const motors = b.shown.reduce((n, { i }) => n + Math.max(1, b.last?.devices[i]?.motors?.length ?? 1), 0);
    const room = (size?.px.h ?? 0) - 44 - 32 - b.shown.length * 34;
    return Math.max(22, Math.min(36, Math.floor(room / Math.max(1, motors))));
  });
  import Aside from '../../panels/Aside.svelte';
  import HeatStrip from '../HeatStrip.svelte';
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    <Aside><span class="mon-aside"><span class="legend">segments queued / depth <i class="k dev"></i> empty → full · grey: no run</span></span></Aside>
    {#key view.epoch}
      {#each b.shown as { d, i } (i)}
        <div class="sub">
          <h3 style:--c={`var(--dev-${i % 6})`}><span class="sw" aria-hidden="true"></span>{d.name} <small>depth {d.queue_depth} segments</small></h3>
          <HeatStrip {view} dev={i} {row} />
        </div>
      {/each}
    {/key}
  </Gate>
</div>
