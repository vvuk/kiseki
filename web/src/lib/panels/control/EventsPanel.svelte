<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Events: the daemon's event log (kept by the app), newest first.
  // Ported from the control page as it was.
  import { clock } from '../../monitor/format';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';

  let { app }: PanelProps = $props();
  const events = $derived(app.events.slice(-100).reverse());
</script>

<Aside><span>{events.length}</span></Aside>

<div class="cp">
  {#if events.length}
    <ol class="events fill">
      {#each events as e (e.seq)}
        <li class={e.level}>
          <span class="t num">{clock(e.t_s)}</span>
          <span class="lvl">{e.level}</span>
          <span class="msg">{e.message}</span>
        </li>
      {/each}
    </ol>
  {:else}
    <p class="empty">No events yet: state changes, job changes, warnings and faults appear here.</p>
  {/if}
</div>
