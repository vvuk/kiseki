<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The printer builder's overview: every top-level node of the config
     (its includes' too) as a card in its group, with a one-line summary
     and its error and warning marks; the checklist "Before it can print";
     the catalogue of components to add. A card opens the component's
     guided page, or the tree at that node for the rest: nothing in the
     file is hidden. -->
<script lang="ts">
  import { catalogue, GROUPS, type CatalogueEntry, type Component, type Merged } from '../builder';
  import { progress, type Action, type CheckItem } from '../checklist';
  import type { Schema } from '../types';

  let {
    comps,
    items,
    schema,
    merged,
    readOnly,
    busy,
    includeErrors,
    onopen,
    onaction,
    onadd,
  }: {
    comps: Component[];
    items: CheckItem[];
    schema: Schema | null;
    merged: Merged[];
    readOnly: boolean;
    busy: boolean;
    /** Includes that could not be read: `name: why`. */
    includeErrors: string[];
    onopen: (c: Component) => void;
    onaction: (a: Action) => void;
    onadd: (e: CatalogueEntry) => void;
  } = $props();

  let query = $state('');
  let all = $state(false);
  const entries = $derived(catalogue(schema, merged, query));
  const shown = $derived(all || query ? entries : entries.filter((e) => e.key));
  const groups = $derived(GROUPS.map((g) => ({ ...g, comps: comps.filter((c) => c.group === g.id) })).filter((g) => g.comps.length));
  const prog = $derived(progress(items));
</script>

<div class="builder" data-testid="components">
  <div class="main">
    {#each includeErrors as e (e)}<p class="banner fault" role="alert">Cannot read an include: {e}</p>{/each}
    {#if !comps.length}
      <div class="card empty">
        <p>The config has no components yet.</p>
        <p class="small muted">Start with the checklist: each open item has a button that adds what it needs. Or pick from <b>Add component</b>.</p>
      </div>
    {/if}
    {#each groups as g (g.id)}
      <section class="group" aria-labelledby={`grp-${g.id}`}>
        <h3 id={`grp-${g.id}`}>{g.title}</h3>
        <div class="cards">
          {#each g.comps as c (c.key)}
            <button type="button" class="comp" class:err={c.errors > 0} class:warn={!c.errors && c.warnings > 0} class:inc={!!c.from} onclick={() => onopen(c)} data-testid="comp" data-key={c.key}>
              <span class="t">
                <b class="mono">{c.title}</b>
                {#if c.errors}<span class="tag fault">{c.errors === 1 ? 'error' : `${c.errors} errors`}</span>
                {:else if c.warnings}<span class="tag warn">{c.warnings === 1 ? 'warning' : `${c.warnings} warnings`}</span>{/if}
                {#if c.from}<span class="tag" title={`Defined in ${c.from}`}>from {c.from.split('/').pop()}</span>
                {:else if c.overrides}<span class="tag accent" title={`Merges into the one in ${c.overrides}`}>over {c.overrides.split('/').pop()}</span>{/if}
              </span>
              <span class="s">{c.errors || c.warnings ? (c.message ?? c.summary) : c.summary || ' '}</span>
              {#if !c.guided}<span class="g small dim">opens in the tree</span>{/if}
            </button>
          {/each}
        </div>
      </section>
    {/each}
  </div>

  <aside class="side">
    <section class="card check" aria-labelledby="check-h" data-testid="checklist">
      <h3 id="check-h">Before it can print <span class="small dim">{prog.done} of {prog.total}</span></h3>
      <ul class="items">
        {#each items as it (it.id)}
          <li class={`it ${it.state}`} data-testid="check-item" data-id={it.id} data-state={it.state}>
            <span class="ck" aria-hidden="true">{it.state === 'ok' ? '✓' : it.state === 'optional' ? '' : '!'}</span>
            <span class="body">
              <span>{it.label}{#if it.level === 'optional'}<span class="small dim lvl">optional</span>{:else if it.level === 'print' && it.state !== 'ok'}<span class="small dim lvl">to print</span>{/if}</span>
              {#if it.detail && it.state !== 'optional'}<span class="small detail">{it.detail}</span>{/if}
              {#if it.action && !readOnly}
                <button type="button" class="btn link sm act" disabled={busy} onclick={() => onaction(it.action!)} data-testid="check-action">{it.action.label}</button>
              {/if}
            </span>
            <span class="sr-only">{it.state === 'ok' ? 'done' : it.state === 'optional' ? 'optional, not there' : it.state === 'error' ? 'has an error' : 'missing'}</span>
          </li>
        {/each}
      </ul>
      <p class="small dim foot">The daemon's check decides whether the config loads; this list is the minimum for a print.</p>
    </section>

    {#if !readOnly}
      <section class="card cat" aria-labelledby="cat-h" data-testid="catalogue">
        <h3 id="cat-h">Add component</h3>
        <input type="search" placeholder="Search: heater, probe, mesh…" bind:value={query} aria-label="Search components" data-testid="cat-search" />
        <ul class="entries">
          {#each shown as e (e.id)}
            <li>
              <button type="button" class="entry" disabled={busy} onclick={() => onadd(e)} data-testid="cat-item" data-id={e.id}>
                <b>{e.label}</b>
                <span class="small muted">{e.help}</span>
              </button>
            </li>
          {:else}
            <li class="small dim">Nothing matches.</li>
          {/each}
        </ul>
        {#if !query && entries.length > shown.length}
          <button type="button" class="btn link sm" onclick={() => (all = true)} data-testid="cat-all">Show all {entries.length}</button>
        {:else if !query && all}
          <button type="button" class="btn link sm" onclick={() => (all = false)}>Key components only</button>
        {/if}
      </section>
    {/if}
  </aside>
</div>

<style>
  .builder {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(300px, 380px);
    gap: var(--s3);
    align-items: start;
  }
  .main {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    min-width: 0;
  }
  .group h3 {
    margin: 0 0 var(--s2);
    font-size: var(--f-sm);
    text-transform: uppercase;
    letter-spacing: 0.04em;
    color: var(--text-2);
  }
  .cards {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(230px, 1fr));
    gap: var(--s2);
  }
  .comp {
    display: flex;
    flex-direction: column;
    gap: 3px;
    text-align: left;
    padding: 10px 12px;
    border: 1px solid var(--border);
    border-left: 3px solid var(--border);
    border-radius: var(--r);
    background: var(--surface);
    color: var(--text);
    font: inherit;
    cursor: pointer;
    min-width: 0;
  }
  .comp:hover {
    border-color: var(--accent);
  }
  .comp.err {
    border-left-color: var(--fault);
  }
  .comp.warn {
    border-left-color: var(--warn);
  }
  .comp.inc {
    background: var(--surface-2);
  }
  .t {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .t b {
    font-size: 13px;
    overflow-wrap: anywhere;
  }
  .s {
    font-size: var(--f-sm);
    color: var(--text-2);
    overflow-wrap: anywhere;
  }
  .comp.err .s {
    color: var(--danger-text);
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    position: sticky;
    top: calc(var(--bar-h) + 12px);
  }
  .check h3,
  .cat h3 {
    display: flex;
    justify-content: space-between;
    align-items: baseline;
    gap: 8px;
  }
  .items {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .it {
    display: grid;
    grid-template-columns: 22px minmax(0, 1fr);
    gap: 6px;
    padding: 6px 0;
    border-top: 1px solid var(--border);
    font-size: 13.5px;
  }
  .it:first-child {
    border-top: 0;
  }
  .ck {
    display: inline-grid;
    place-items: center;
    width: 18px;
    height: 18px;
    border-radius: 50%;
    border: 1px solid var(--border);
    font-size: 11px;
    font-weight: 700;
    margin-top: 1px;
  }
  .it.ok .ck {
    background: var(--ok);
    border-color: var(--ok);
    color: var(--accent-fg);
  }
  .it.todo .ck,
  .it.error .ck {
    background: var(--danger-bg);
    border-color: var(--fault);
    color: var(--danger-text);
  }
  .body {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: 2px;
    min-width: 0;
  }
  .detail {
    color: var(--text-3);
    overflow-wrap: anywhere;
  }
  .it.error .detail {
    color: var(--danger-text);
  }
  .lvl {
    margin-left: 6px;
  }
  .act {
    min-height: 24px;
    padding: 0;
  }
  .foot {
    margin: var(--s2) 0 0;
  }
  .cat input {
    width: 100%;
  }
  .entries {
    list-style: none;
    margin: var(--s2) 0 0;
    padding: 0;
    max-height: 46vh;
    overflow: auto;
  }
  .entry {
    display: flex;
    flex-direction: column;
    gap: 1px;
    width: 100%;
    text-align: left;
    padding: 6px 8px;
    border: 0;
    border-radius: var(--r);
    background: transparent;
    color: var(--text);
    font: inherit;
    cursor: pointer;
  }
  .entry:hover:not(:disabled),
  .entry:focus-visible {
    background: var(--accent-soft);
  }
  .empty p {
    margin: 0 0 4px;
  }
  @media (max-width: 1099px) {
    .builder {
      grid-template-columns: minmax(0, 1fr);
    }
    .side {
      position: static;
      order: -1;
    }
  }
</style>
