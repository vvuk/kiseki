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
  import Lazy from '../lib/shell/Lazy.svelte';
  import { editBarChunk, layoutFilesChunk, libraryChunk } from '../lib/shell/chunk';
  import { known, panelDef } from '../lib/panels/registry';
  import { loadPanel } from '../lib/panels/types';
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
  // The code of this tab's panels that is loaded on demand: asked for at
  // once, beside the grid's own (K-852), not when each frame mounts.
  $effect.pre(() => {
    for (const p of tab.panels) {
      const d = panelDef(p.type);
      if (d && !d.component) void loadPanel(d).catch(() => {});
    }
  });
  const editing = $derived(layouts.editing);
  // The edit bar's code (loaded on demand): until it is there the grid
  // stays locked (no move, no remove, no resize: nothing could be saved);
  // its failure box offers Retry and Leave edit mode.
  let barReady = $state(!!editBarChunk.loaded());
  const gridEditing = $derived(editing && barReady);
  // Leave edit mode from that box with unsaved changes (an edit made on
  // another tab of the session): asked here, in the main chunk.
  let leaveAsk = $state(false);
  $effect(() => {
    if (!editing) leaveAsk = false;
  });
  function leaveEdit() {
    if (layouts.dirty) leaveAsk = true;
    else layouts.cancel();
  }
  // Leaving the page with unsaved changes: the browser asks. Here, not
  // in the edit bar's chunk, so it holds while that chunk is missing.
  $effect(() => {
    if (!layouts.dirty) return;
    const f = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', f);
    return () => window.removeEventListener('beforeunload', f);
  });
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
  <Lazy load={editBarChunk} what="the edit bar" onclose={leaveEdit} closeText="Leave edit mode" onready={() => (barReady = true)}>
    {#snippet children({ default: EditBar })}<EditBar {layouts} bind:library {narrow} onfiles={(a) => (files = a)} />{/snippet}
  </Lazy>
  {#if gridEditing && library && narrow}
    <Lazy load={libraryChunk} what="the panel library" onclose={() => (library = false)}>
      {#snippet children({ default: Library })}<Library {app} inline onadd={(t) => add(t)} onclose={() => (library = false)} on={tab.panels.map((p) => p.type)} />{/snippet}
    </Lazy>
  {/if}
  {#if leaveAsk}
    <p class="notice" role="alert" data-testid="leave-ask">
      This layout has unsaved changes and the edit bar that saves them did not load. Discard them?
      <button class="ask-b" onclick={() => layouts.cancel()} data-testid="leave-discard">Discard the changes</button>
      <button class="ask-b" onclick={() => (leaveAsk = false)} data-testid="leave-keep">Keep editing</button>
    </p>
  {/if}
  {#if moveWhy}<p class="notice" role="status" data-testid="move-why">{moveWhy}</p>{/if}
{:else if layouts.notice}
  <p class="notice" role="status" data-testid="layout-notice">{layouts.notice}</p>
{/if}
{#if files !== undefined}
  <Lazy load={layoutFilesChunk} what="the layout file box" floating onclose={() => (files = undefined)}>
    {#snippet children({ default: LayoutFiles })}<LayoutFiles {layouts} tabId={TAB} anchor={files ?? null} onclose={() => (files = undefined)} />{/snippet}
  </Lazy>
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
      editing={gridEditing}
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
  {#if gridEditing && library && !narrow}
    <Lazy load={libraryChunk} what="the panel library" onclose={() => (library = false)}>
      {#snippet children({ default: Library })}<Library {app} onadd={(t) => add(t)} onclose={() => (library = false)} on={tab.panels.map((p) => p.type)} />{/snippet}
    </Lazy>
  {/if}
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
  .ask-b {
    min-height: var(--control-h);
    margin-left: var(--s2);
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  @media (pointer: coarse) {
    .ask-b {
      min-height: 44px;
    }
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
