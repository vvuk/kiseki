<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // A layout tab (`#/<tab id>`: the Dashboard, the Monitor, Calibrate):
  // a grid of panels from the layout document, edited in place (edit
  // mode). The panels on it know its id (`useTab`): the monitor's panels
  // share one time view per tab by it.
  import { onMount, untrack } from 'svelte';
  import { useApp } from '../lib/shell/app.svelte';
  import { useLayouts } from '../lib/panels/store.svelte';
  import Grid, { NARROW_PX } from '../lib/panels/Grid.svelte';
  import EditBar from '../lib/panels/EditBar.svelte';
  import Library from '../lib/panels/Library.svelte';
  import { panelDef } from '../lib/panels/registry';
  import { provideTab } from '../lib/panels/tab-context';

  let { tabId }: { tabId: string } = $props();
  // A page is made per tab (keyed by its id in App.svelte).
  const TAB = untrack(() => tabId);
  provideTab(TAB);
  const app = useApp();
  const layouts = useLayouts();
  const tab = $derived(layouts.draft?.id === TAB ? layouts.draft : layouts.tab(TAB));
  const editing = $derived(layouts.draft?.id === TAB);
  let library = $state(false);
  let narrow = $state(false);

  onMount(() => {
    const m = window.matchMedia(`(max-width: ${NARROW_PX - 1}px)`);
    const f = () => (narrow = m.matches);
    f();
    m.addEventListener('change', f);
    return () => m.removeEventListener('change', f);
  });
  $effect(() => {
    if (!editing) library = false;
  });

  function add(type: string, at?: { x: number; y: number }) {
    const d = panelDef(type);
    if (!d) return;
    const p = layouts.add(type, d.sizes.basic, at);
    if (p) requestAnimationFrame(() => document.querySelector(`[data-panel="${p.id}"]`)?.scrollIntoView({ block: 'nearest', behavior: 'smooth' }));
  }
</script>

{#if editing}
  <EditBar {layouts} bind:library {narrow} />
  {#if library && narrow}<Library {app} inline onadd={(t) => add(t)} onclose={() => (library = false)} />{/if}
{:else if layouts.notice}
  <p class="notice" role="status" data-testid="layout-notice">{layouts.notice}</p>
{/if}

<!-- The library sits beside the grid (the grid narrows), so it never
     covers the edit bar, a panel or the top bar. -->
<div class="work">
  <div class="gridwrap">
    <Grid
      {app}
      {tab}
      {editing}
      onplace={(m) => layouts.place(m)}
      onremove={(id) => layouts.remove(id)}
      ondrop={(type, at) => add(type, at)}
      onpanel={(id, c) => layouts.setPanel(id, c, TAB)}
    />
  </div>
  {#if editing && library && !narrow}<Library {app} onadd={(t) => add(t)} onclose={() => (library = false)} />{/if}
</div>

<style>
  .work {
    display: flex;
    align-items: flex-start;
    gap: var(--s4);
  }
  .gridwrap {
    flex: 1 1 auto;
    min-width: 0;
  }
  .notice {
    margin: 0 0 var(--s3);
    padding: var(--s2) var(--s3);
    border: 1px solid color-mix(in srgb, var(--warn) 50%, var(--border));
    border-radius: var(--r);
    color: var(--text-2);
    font-size: var(--f-sm);
  }
</style>
