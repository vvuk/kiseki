<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The tab's time view when it is not the live one, in every monitor
  // panel (the "Monitor controls" panel may not be on the tab): paused,
  // zoomed, devices hidden; each with its undo. Values that look current
  // but are frozen are this tab's worst failure.
  import { clock } from '../format';
  import type { MonitorView } from '../view.svelte';
  import type { Bits } from './bits.svelte';

  let { view, bits }: { view: MonitorView; bits: Bits } = $props();
  const hidden = $derived(bits.devs.length - bits.shown.length);
</script>

{#if view.paused || view.zoom || hidden > 0}
  <p class="viewchip" role="status" data-testid="monitor-viewchip">
    {#if view.paused}
      <span class="chip warn" data-testid="viewchip-paused"
        >Paused · <button type="button" onclick={() => view.togglePause()} data-testid="viewchip-resume">resume</button></span
      >
    {/if}
    {#if view.zoom}
      <span class="chip" data-testid="viewchip-zoomed"
        >Zoomed {clock(view.zoom[0])} – {clock(view.zoom[1])} · <button type="button" onclick={() => view.resetZoom()} data-testid="viewchip-reset">reset</button></span
      >
    {/if}
    {#if hidden > 0}
      <span class="chip" data-testid="viewchip-hidden"
        >{hidden} {hidden === 1 ? 'device' : 'devices'} hidden · <button type="button" onclick={() => view.showAll()} data-testid="viewchip-show">show</button></span
      >
    {/if}
  </p>
{/if}

<style>
  .viewchip {
    margin: 0;
    flex: none;
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
    font-size: var(--f-xs);
  }
  .chip {
    border: 1px solid var(--border);
    border-radius: 999px;
    padding: 0 var(--s2);
    color: var(--text-2);
    white-space: nowrap;
    background: var(--surface-2);
  }
  .chip.warn {
    color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 60%, var(--border));
    font-weight: 600;
  }
  .chip button {
    font: inherit;
    color: var(--accent);
    background: none;
    border: 0;
    padding: 0;
    cursor: pointer;
    text-decoration: underline;
  }
</style>
