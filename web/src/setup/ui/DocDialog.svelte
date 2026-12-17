<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A section of Kiseki's docs (a schema node's `doc` reference) in a
     dialog: the docs ship with the page, so this works without a network.
     Links to other sections open here; outside links in a new tab. -->
<script lang="ts">
  import Modal from './Modal.svelte';
  import { blocks, linkTarget, loadDoc, section, splitRef, type Block, type Inline } from '../docs';

  let { ref, onclose }: { ref: string; onclose: () => void } = $props();

  // svelte-ignore state_referenced_locally
  let cur = $state(ref);
  let body = $state<Block[] | null>(null);
  let error = $state<string | null>(null);
  const where = $derived(splitRef(cur));

  $effect(() => {
    const { file, anchor } = where;
    body = null;
    error = null;
    void loadDoc(file).then((t) => {
      if (t === null) {
        error = `docs/${file} is not part of this page.`;
        return;
      }
      const s = section(t, anchor);
      if (s === null) error = `docs/${file} has no section “${anchor}”; the whole file follows.`;
      body = blocks(s ?? t);
    });
  });

  function follow(e: MouseEvent, href: string) {
    const t = linkTarget(href, where.file);
    if (t && 'doc' in t) {
      e.preventDefault();
      cur = t.doc;
    }
  }

  function hrefOf(href: string): string | undefined {
    const t = linkTarget(href, where.file);
    return t && 'url' in t ? t.url : t ? '#' : undefined;
  }
</script>

{#snippet line(xs: Inline[])}
  {#each xs as x, i (i)}
    {#if x.t === 'code'}<code>{x.text}</code>{:else if x.t === 'b'}<b>{x.text}</b>{:else if x.t === 'link'}{@const h = hrefOf(x.href)}{#if h}<a href={h} target={h === '#' ? undefined : '_blank'} rel="noreferrer" onclick={(e) => follow(e, x.href)}>{x.text}</a>{:else}{x.text}{/if}{:else}{x.text}{/if}
  {/each}
{/snippet}

<Modal title={`docs/${where.file}${where.anchor ? `#${where.anchor}` : ''}`} {onclose} wide testid="doc-dialog">
  <div class="doc">
    {#if error}<p class="small dim">{error}</p>{/if}
    {#if body}
      {#each body as b, i (i)}
        {#if b.type === 'h'}
          {#if b.level <= 2}<h3>{@render line(b.inlines)}</h3>{:else}<h4>{@render line(b.inlines)}</h4>{/if}
        {:else if b.type === 'p'}
          <p>{@render line(b.inlines)}</p>
        {:else if b.type === 'ul'}
          <ul>{#each b.items as it, k (k)}<li>{@render line(it)}</li>{/each}</ul>
        {:else if b.type === 'code'}
          <pre class="mono">{b.text}</pre>
        {:else}
          <div class="tw">
            <table>
              <thead><tr>{#each b.head as c, k (k)}<th>{@render line(c)}</th>{/each}</tr></thead>
              <tbody>{#each b.rows as r, k (k)}<tr>{#each r as c, j (j)}<td>{@render line(c)}</td>{/each}</tr>{/each}</tbody>
            </table>
          </div>
        {/if}
      {/each}
    {:else if !error}
      <p class="dim">Reading…</p>
    {/if}
  </div>
  <div class="row"><button class="btn" onclick={onclose}>Close</button></div>
</Modal>

<style>
  .doc {
    max-height: 70vh;
    overflow: auto;
    font-size: 14px;
    line-height: 1.5;
  }
  .doc h3,
  .doc h4 {
    margin: var(--s3) 0 var(--s1);
  }
  .doc p,
  .doc ul {
    margin: 0 0 var(--s2);
  }
  .doc code {
    font-family: var(--mono);
    font-size: 12.5px;
    background: var(--surface-2);
    padding: 0 3px;
    border-radius: 3px;
  }
  pre {
    background: var(--surface-2);
    padding: var(--s2);
    border-radius: var(--r);
    overflow: auto;
    font-size: 12.5px;
  }
  .tw {
    overflow-x: auto;
    margin-bottom: var(--s2);
  }
  table {
    border-collapse: collapse;
    font-size: 13px;
  }
  th,
  td {
    border: 1px solid var(--border);
    padding: 4px 6px;
    text-align: left;
    vertical-align: top;
  }
  .row {
    display: flex;
    justify-content: flex-end;
    margin-top: var(--s2);
  }
</style>
