<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A panel type's component outside the grid (the top bar's popovers):
     the same component as on a tab, not a copy, in its basic view, with
     its wants attached while shown, `objs` narrowed to them as the frame
     does, the panel's header line (`Aside`) rendered by the owner through
     `aside`, and an error boundary. -->
<script lang="ts">
  import { onDestroy, untrack, type Snippet } from 'svelte';
  import { provideFault, type App } from '../shell/app.svelte';
  import { AsideSlot, provideAside } from './aside-slot.svelte';
  import { panelDef } from './registry';
  import { loadPanel, loadedPanel } from './types';

  let {
    app,
    type,
    options = {},
    onaside,
  }: {
    app: App;
    type: string;
    options?: Record<string, unknown>;
    /** The panel's header line, for the owner to show. */
    onaside?: (s: Snippet | null) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  const def = panelDef(type);
  const aside = new AsideSlot();
  provideAside(aside);
  $effect(() => {
    const s = aside.snippet;
    untrack(() => onaside?.(s));
  });
  let fault = $state<{ e: unknown } | null>(null);
  let loadTry = $state(0);
  provideFault((e) => (fault = { e }));
  const detach = untrack(() => (def ? app.attach({}, def.want) : () => {}));
  onDestroy(() => detach());
  const objs = $derived(def ? app.objs.narrow(def.want) : app.objs);
  let bw = $state(0);
  let bh = $state(0);
  const size = $derived({ w: def?.sizes.basic.w ?? 4, h: def?.sizes.basic.h ?? 4, px: { w: bw, h: bh } });
  const opts = $derived({ ...(def?.defaults ?? {}), ...options });
</script>

<div class="host" bind:clientWidth={bw} bind:clientHeight={bh} data-testid={`host-${type}`}>
  {#if !def}
    <p>Unknown panel type {type}.</p>
  {:else if fault}
    <p class="broken" role="alert">This stopped: {fault.e instanceof Error ? fault.e.message : String(fault.e)}</p>
  {:else}
    <svelte:boundary onerror={(e) => console.error(`popover ${type}:`, e)}>
      {@const Ready = loadedPanel(def)}
      {#if Ready}
        <Ready {app} {objs} view="basic" options={opts} setOptions={() => {}} {size} />
      {:else}
        {#key loadTry}
          {#await loadPanel(def)}
            <p class="muted" role="status">Loading…</p>
          {:then C}
            <C {app} {objs} view="basic" options={opts} setOptions={() => {}} {size} />
          {:catch}
            <p class="broken" role="alert">This did not load: the printer did not send its code. <button onclick={() => loadTry++}>Retry</button></p>
          {/await}
        {/key}
      {/if}
      {#snippet failed(error)}
        <p class="broken" role="alert">This stopped: {error instanceof Error ? error.message : String(error)}</p>
      {/snippet}
    </svelte:boundary>
  {/if}
</div>

<style>
  .host {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  .muted {
    color: var(--text-3);
    font-size: var(--f-sm);
  }
  .broken {
    color: var(--fault);
    font-size: var(--f-sm);
  }
</style>
