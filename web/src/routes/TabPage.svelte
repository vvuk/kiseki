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
  import { known, panelDef } from '../lib/panels/registry';
  import LayoutFiles from '../lib/panels/LayoutFiles.svelte';
  import { copyPanelTo, duplicatePanel, movePanelInOrder } from '../lib/panels/doc-ops';
  import { provideTab } from '../lib/panels/tab-context';
  import { theme } from '../lib/theme.svelte';

  let { tabId }: { tabId: string } = $props();
  // A page is made per tab (keyed by its id in App.svelte).
  const TAB = untrack(() => tabId);
  provideTab(TAB);
  const app = useApp();
  const layouts = useLayouts();
  // The edit session spans every tab; this one is the tab shown.
  const tab = $derived(layouts.tab(TAB));
  const editing = $derived(layouts.editing);
  layouts.current = TAB;
  let library = $state(false);
  let narrow = $state(false);
  let files = $state<HTMLElement | null | undefined>(undefined);
  // Why a phone move up or down was refused (shown under the edit bar).
  let moveWhy = $state<string | null>(null);
  $effect(() => {
    if (!editing || !narrow) moveWhy = null;
  });
  const empty = $derived(tab.panels.length === 0);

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
    const p = layouts.add(type, d.sizes.basic, at, TAB);
    if (p)
      requestAnimationFrame(() => {
        const el = document.querySelector(`[data-panel="${p.id}"]`);
        if (el && typeof el.scrollIntoView === 'function') el.scrollIntoView({ block: 'nearest', behavior: theme.reduceMotion ? 'auto' : 'smooth' });
      });
  }
</script>

{#if editing}
  <EditBar {layouts} bind:library {narrow} onfiles={(a) => (files = a)} />
  {#if library && narrow}<Library {app} inline onadd={(t) => add(t)} onclose={() => (library = false)} on={tab.panels.map((p) => p.type)} />{/if}
  {#if moveWhy}<p class="notice" role="status" data-testid="move-why">{moveWhy}</p>{/if}
{:else if layouts.notice}
  <p class="notice" role="status" data-testid="layout-notice">{layouts.notice}</p>
{/if}
{#if files !== undefined}
  <LayoutFiles {layouts} tabId={TAB} anchor={files} onclose={() => (files = undefined)} />
{/if}

{#if empty}
  <div class="empty" data-testid="tab-empty">
    <h2>{tab.name} has no panels yet</h2>
    <p>{editing ? 'Open the panel library and click a panel to add it, or drag one onto the grid.' : 'Add panels to make this tab yours: edit mode opens with the panel library.'}</p>
    {#if !(editing && library)}
      <button
        class="add"
        onclick={() => {
          layouts.edit(TAB);
          library = true;
        }}
        data-testid="tab-empty-add">Add panels</button
      >
    {/if}
  </div>
{/if}

<!-- The library sits beside the grid (the grid narrows), so it never
     covers the edit bar, a panel or the top bar. -->
<div class="work">
  <div class="gridwrap">
    <Grid
      {app}
      {tab}
      {editing}
      onplace={(m) => layouts.place(m, TAB)}
      onremove={(id) => layouts.remove(id, TAB)}
      onmove={(id, d) => {
        moveWhy = layouts.apply((doc) => movePanelInOrder(doc, TAB, id, d));
        requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-panel="${id}"] [data-testid="${d < 0 ? 'panel-up' : 'panel-down'}"]`)?.focus());
      }}
      onduplicate={(id) => layouts.apply((d) => duplicatePanel(d, TAB, id, known))}
      oncopy={(id, to) => layouts.apply((d) => copyPanelTo(d, TAB, id, to, known))}
      tabs={layouts.shown.tabs.filter((t) => t.id !== TAB).map((t) => ({ id: t.id, name: t.name }))}
      ondrop={(type, at) => add(type, at)}
      onpanel={(id, c) => layouts.setPanel(id, c, TAB)}
    />
  </div>
  {#if editing && library && !narrow}<Library {app} onadd={(t) => add(t)} onclose={() => (library = false)} on={tab.panels.map((p) => p.type)} />{/if}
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
  .empty {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: var(--s2);
    margin: 0 0 var(--s3);
    padding: var(--s5);
    border: 1px dashed color-mix(in srgb, var(--accent) 55%, var(--border));
    border-radius: var(--panel-radius);
    background: color-mix(in srgb, var(--accent-soft) 60%, var(--surface));
  }
  .empty h2 {
    margin: 0;
    font-size: var(--f-lg);
  }
  .empty p {
    margin: 0;
    color: var(--text-2);
  }
  .add {
    height: var(--control-h);
    padding: 0 16px;
    border: 1px solid var(--accent);
    border-radius: var(--radius-control);
    background: var(--accent);
    color: var(--accent-fg);
    font: 600 var(--f-md) var(--font);
    cursor: pointer;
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
