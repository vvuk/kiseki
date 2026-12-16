<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The telemetry stream's events, newest first; one selected zooms the
  // tab's charts to ±15 s around it.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import Aside from '../../panels/Aside.svelte';
  import { clock } from '../format';

  const events = $derived.by(() => {
    void view.tick;
    void view.link;
    return view.store.events.slice(-200).reverse();
  });
  const eventCol = (l: string) => (l === 'fault' ? 'fault' : l === 'warn' ? 'warn' : 'info');
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    <Aside><span class="mon-aside"><span>{events.length} · select one to zoom to it</span></span></Aside>
    {#if events.length}
      <ol class="events">
        {#each events as e (`${e.t_s}|${e.source}|${e.message}`)}
          <li>
            <button class="ev {eventCol(e.level)}" onclick={() => void view.zoomTo(e.t_s - 15, e.t_s + 15)}>
              <span class="t num">{clock(e.t_s)}</span>
              <span class="lvl">{e.level}</span>
              <span class="src">{e.source}</span>
              <span class="msg">{e.message}</span>
            </button>
          </li>
        {/each}
      </ol>
    {:else}
      <p class="empty">No events yet: state changes, job changes, warnings and faults appear here.</p>
    {/if}
  </Gate>
</div>
