<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- One component of the printer config, guided: the schema form of its
     node with board-aware pickers (sockets of the device's board, names
     of other components), a form for each of its parts (a link, an
     endstop, homing, a sensor type...) with buttons to add the missing
     ones; beside it the component's KDL and what the board states about
     the sockets it uses. A component an include defines is shown read
     only, with "Copy here to change" and "Remove here". -->
<script lang="ts">
  import ArrowLeft from '@lucide/svelte/icons/arrow-left';
  import NodeForm from './NodeForm.svelte';
  import { componentKey, type Component, type Merged } from '../builder';
  import { pathKey, placedOn, schemaNodeFor, uniqueExample, type Placed } from '../tree';
  import { Offsets } from '../text';
  import { count } from '../words';
  import type { FormField } from '../form';
  import type { Picker } from '../pickers';
  import type { Edit, NodePath, OutlineNode, Schema } from '../types';

  let {
    comp,
    entry,
    own,
    nodes,
    text,
    includeText,
    schema,
    placed,
    facts,
    readOnly,
    pick,
    onedit,
    onback,
    onremove,
    ondoc,
    ontree,
  }: {
    comp: Component;
    entry: Merged;
    /** This file's node of it, or null (an include defines it). */
    own: OutlineNode | null;
    nodes: OutlineNode[] | null;
    text: string;
    /** The text of the include that defines it (`comp.from`). */
    includeText: string | null;
    schema: Schema | null;
    placed: Placed[];
    facts: { title: string; lines: string[] }[];
    readOnly: boolean;
    pick: (chain: string[]) => (f: FormField) => Picker | null;
    onedit: (e: Edit[]) => Promise<string | null>;
    onback: () => void;
    onremove: () => void;
    ondoc: (ref: string) => void;
    ontree: (path: NodePath) => void;
  } = $props();

  const s = $derived(schemaNodeFor(schema, [comp.name]));
  const path = $derived(comp.path);
  const errs = $derived(path ? placed.filter((p) => p.path && p.path[0] === path[0] && p.diag.severity === 'error').length : 0);
  /** Its parts: children with a vocabulary of their own. */
  const parts = $derived.by(() => {
    if (!own || !path) return [];
    return (own.children ?? [])
      .map((c, k) => ({ c, k, s: schemaNodeFor(schema, [comp.name, c.name]) }))
      .filter((x) => !!x.s || !s?.values.some((v) => v.name === x.c.name));
  });
  const missing = $derived.by(() => {
    if (!s || !own) return [];
    const here = new Set((own.children ?? []).map((c) => c.name));
    return s.children
      .map((c) => schemaNodeFor(schema, [comp.name, c]))
      .filter((x): x is NonNullable<typeof x> => !!x && (x.repeat !== 'single' || !here.has(x.name)));
  });
  const kdl = $derived.by(() => {
    if (own) return new Offsets(text).slice(own.span);
    if (includeText !== null) return new Offsets(includeText).slice(entry.node.span);
    return '';
  });

  function addPart(name: string) {
    if (!path || !own) return;
    const ps = schemaNodeFor(schema, [comp.name, name]);
    if (!ps) return;
    void onedit([{ op: 'add-node', parent: path, index: null, text: uniqueExample(ps, own.children ?? []) }]);
  }

  function removePart(k: number) {
    if (!path) return;
    void onedit([{ op: 'remove-node', node: [...path, k] }]);
  }

  function copyHere() {
    // A top-level node of the include: its text moves as it is.
    void onedit([{ op: 'add-node', parent: [], index: null, text: kdl }]);
  }

  function removeHere() {
    const sn = schemaNodeFor(schema, [comp.name]);
    const t = sn?.repeat === 'single' || comp.arg === null ? `remove ${comp.name}` : `remove ${comp.name} ${JSON.stringify(comp.arg)}`;
    void onedit([{ op: 'add-node', parent: [], index: null, text: t }]);
  }
</script>

<div class="page" data-testid="component-page" data-key={componentKey(comp.name, comp.arg)}>
  <div class="head">
    <button class="btn sm" onclick={onback} data-testid="comp-back"><ArrowLeft class="size-3.5" aria-hidden="true" />Components</button>
    <h3 class="mono">{comp.title}</h3>
    {#if errs}<span class="tag fault">{count(errs, 'error')}</span>{/if}
    <span class="sp"></span>
    {#if s?.doc}<button class="btn link sm" onclick={() => ondoc(s!.doc!)} data-testid="doc-link">docs: {s.doc}</button>{/if}
    {#if path}<button class="btn link sm" onclick={() => ontree(path!)}>Open in the tree</button>{/if}
    {#if own && !readOnly}<button class="btn sm danger" onclick={onremove} data-testid="comp-remove">Remove</button>{/if}
    <button class="btn sm primary" onclick={onback} data-testid="comp-done">Done</button>
  </div>

  <div class="cols">
    <div class="forms">
      {#if comp.from && !own}
        <div class="card">
          <p>Defined in <span class="mono">{comp.from}</span>, which this config includes. It is not edited here.</p>
          {#if !readOnly}
            <div class="row">
              <button class="btn sm" onclick={copyHere} data-testid="copy-here">Copy here to change</button>
              <button class="btn sm danger" onclick={removeHere} data-testid="remove-here">Remove here</button>
            </div>
            <p class="small dim">Copy: the node goes into this file, which overrides the include's. Remove: writes <span class="mono">remove {comp.name}{comp.arg !== null ? ` "${comp.arg}"` : ''}</span>.</p>
          {/if}
        </div>
      {:else if own && path}
        {#if comp.overrides}<p class="banner small" role="note">This node merges into the one in <span class="mono">{comp.overrides}</span>: only what is set here changes it.</p>{/if}
        <section class="card">
          {#key pathKey(path)}
            <NodeForm node={own} {path} schema={s} placed={placedOn(placed, nodes, schema, path)} {text} {readOnly} pick={pick([comp.name])} {onedit} />
          {/key}
        </section>
        {#each parts as x (x.k)}
          {@const pp = [...path, x.k]}
          <section class="card part" aria-label={x.c.name} data-testid="part" data-name={x.c.name}>
            <div class="ph">
              <h4 class="mono">{x.c.name}{#if typeof x.c.args[0]?.value === 'string' && x.s?.args[0]?.type !== 'ref'}&nbsp;"{x.c.args[0].value}"{/if}</h4>
              <span class="sp"></span>
              {#if x.c.children?.some((g) => !!schemaNodeFor(schema, [comp.name, x.c.name, g.name]))}<button class="btn link sm" onclick={() => ontree(pp)}>Its parts in the tree</button>{/if}
              {#if !readOnly}<button class="btn sm" onclick={() => removePart(x.k)} aria-label={`Remove ${x.c.name}`}>Remove</button>{/if}
            </div>
            {#key pathKey(pp)}
              <NodeForm node={x.c} path={pp} schema={x.s} placed={placedOn(placed, nodes, schema, pp)} {text} {readOnly} pick={pick([comp.name, x.c.name])} {onedit} />
            {/key}
          </section>
        {/each}
        {#if missing.length && !readOnly}
          <div class="adds" role="group" aria-label="Add a part">
            <span class="small muted">Add:</span>
            {#each missing as m (m.name)}<button class="btn sm" title={m.help} onclick={() => addPart(m.name)} data-testid="add-part" data-name={m.name}>{m.name}</button>{/each}
          </div>
        {/if}
      {/if}
    </div>
    <aside class="aside">
      <section class="card">
        <h3>KDL of this component</h3>
        <pre class="code mono" data-testid="comp-kdl">{kdl}</pre>
        <p class="small dim">Comments in the file are kept: a change rewrites only the value it changes.</p>
      </section>
      {#each facts as f (f.title)}
        <section class="card" data-testid="facts">
          <h3>{f.title}</h3>
          <ul class="facts small muted">{#each f.lines as l (l)}<li>{l}</li>{/each}</ul>
          <p class="small dim">From the board file: change these there, not here.</p>
        </section>
      {/each}
    </aside>
  </div>
</div>

<style>
  .page {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    align-items: center;
  }
  .head h3 {
    margin: 0;
    font-size: var(--f-md);
    overflow-wrap: anywhere;
  }
  .sp {
    flex: 1;
  }
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(280px, 380px);
    gap: var(--s3);
    align-items: start;
  }
  .forms {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    min-width: 0;
  }
  .ph {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
    margin-bottom: 4px;
  }
  .ph h4 {
    margin: 0;
    font-size: 13.5px;
  }
  .adds {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    margin: var(--s2) 0;
  }
  .aside {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    position: sticky;
    top: calc(var(--bar-h) + 12px);
  }
  .code {
    margin: 0;
    padding: var(--s2);
    background: var(--surface-2);
    border-radius: var(--r);
    overflow: auto;
    max-height: 40vh;
    font-size: 12.5px;
    white-space: pre;
  }
  .facts {
    margin: 0;
    padding-left: 18px;
  }
  .banner {
    margin: 0;
  }
  @media (max-width: 999px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
    }
    .aside {
      position: static;
    }
  }
</style>
