<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The panel library (edit mode): the panel types by group with their
  // default size; a click adds one below the others, a drag onto the grid
  // puts it there. A column beside the grid (sticky under the top bar),
  // no backdrop: the page and the emergency stop stay usable while it is
  // open. Below 900 px it sits above the grid.
  import { onDestroy, onMount, untrack } from 'svelte';
  import XIcon from '@lucide/svelte/icons/x';
  import type { App } from '../shell/app.svelte';
  import { PANELS } from './registry';
  import { GROUPS } from './types';

  let { app, onadd, onclose, inline = false, on = [] }: { app: App; onadd: (type: string) => void; onclose: () => void; inline?: boolean; on?: string[] } = $props();

  // Search: every word in the title, the blurb or the group.
  let query = $state('');
  const words = $derived(query.toLowerCase().split(/\s+/).filter(Boolean));
  const match = (p: (typeof PANELS)[number], group: string) => words.every((w) => `${p.title} ${p.blurb} ${group}`.toLowerCase().includes(w));
  const onTab = $derived([...new Set(on)].map((t) => PANELS.find((p) => p.type === t)?.title ?? t));

  // What the types' `available` reads, subscribed while the library is
  // open (a type with a probe is listed once its objects say so).
  const probe = Object.assign({}, ...PANELS.map((p) => p.probe ?? {}));
  const detach = untrack(() => (Object.keys(probe).length ? app.attach({}, probe) : () => {}));
  onDestroy(() => detach());
  const groups = $derived(
    GROUPS.map((g) => ({ ...g, panels: PANELS.filter((p) => p.group === g.id && p.available(p.probe ? app.objs.narrow(p.probe) : app.objs) && match(p, g.label)) })).filter((g) => g.panels.length),
  );
  onMount(() => {
    if (!inline) void import('gridstack').then(({ GridStack }) => GridStack.setupDragIn('.lib-item', { appendTo: 'body', helper: 'clone' }));
  });
</script>

<aside class="drawer" class:inline aria-label="Panel library" data-testid="library">
  <header>
    <h2>Add a panel</h2>
    <button class="close" onclick={onclose} aria-label="Close the panel library"><XIcon class="size-4" aria-hidden="true" /></button>
  </header>
  <input class="search" type="search" placeholder="Search panels" aria-label="Search panels" bind:value={query} data-testid="library-search" />
  <p class="hint">Click to add one in the first free place{inline ? '' : ', or drag one onto the grid'}.</p>
  {#if !groups.length}<p class="hint" data-testid="library-none">No panel matches “{query}”.</p>{/if}
  {#each groups as g (g.id)}
    <section>
      <h3>{g.label}</h3>
      {#each g.panels as p (p.type)}
        <button class="lib-item" data-type={p.type} {...{ 'gs-w': p.sizes.basic.w, 'gs-h': p.sizes.basic.h }} onclick={() => onadd(p.type)} title={p.blurb} data-testid="library-item">
          <span class="name">{p.title}</span>
          <span class="size">{p.sizes.basic.w}×{p.sizes.basic.h}</span>
          <span class="blurb">{p.blurb}</span>
        </button>
      {/each}
    </section>
  {/each}
  {#if onTab.length}<p class="hint on" data-testid="library-on">Already on this tab: {onTab.join(', ')}. A panel can be added more than once.</p>{/if}
</aside>

<style>
  .drawer {
    position: sticky;
    top: calc(var(--bar-h) + var(--s3));
    max-height: calc(100vh - var(--bar-h) - 2 * var(--s3));
    flex: none;
    width: 290px;
    overflow-y: auto;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r);
    box-shadow: var(--shadow-lg, 0 8px 24px rgb(0 0 0 / 0.25));
    padding: var(--s3);
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .drawer.inline {
    position: static;
    max-height: none;
    width: auto;
    margin-bottom: var(--s3);
    box-shadow: none;
  }
  header {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  h2 {
    margin: 0;
    font-size: var(--f-md);
    font-weight: 600;
  }
  h3 {
    margin: var(--s2) 0 var(--s1);
    font-size: 11px;
    text-transform: uppercase;
    letter-spacing: 0.06em;
    color: var(--text-3);
    font-weight: 600;
  }
  .hint {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .search {
    flex: none;
    min-height: var(--control-h);
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--bg);
    color: var(--text);
    font: var(--f-md) var(--font);
  }
  .on {
    margin-top: var(--s2);
    color: var(--text-3);
  }
  section {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .lib-item {
    display: grid;
    grid-template-columns: 1fr auto;
    gap: 2px var(--s2);
    text-align: left;
    font: inherit;
    padding: 8px 10px;
    border: 1px solid var(--border);
    border-radius: 8px;
    background: var(--surface-2);
    color: var(--text);
    cursor: grab;
  }
  .lib-item:hover {
    border-color: var(--accent);
  }
  .name {
    font-weight: 600;
    font-size: 13px;
  }
  .size {
    font-family: var(--mono);
    font-size: 11px;
    color: var(--text-3);
  }
  .blurb {
    grid-column: 1 / -1;
    font-size: 12px;
    color: var(--text-2);
  }
  .close {
    border: 0;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
    padding: 4px;
    border-radius: 6px;
    display: inline-flex;
  }
  .close:hover {
    background: var(--surface-2);
  }
  /* The drag helper (a clone gridstack puts on <body>): under the banners
     and the top bar (gridstack's own 10000 would cover the banners;
     Grid.svelte, "Stacking"). */
  :global(body > .lib-item.ui-draggable-dragging) {
    z-index: 30 !important;
  }
</style>
