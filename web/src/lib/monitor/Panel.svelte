<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  import type { Snippet } from 'svelte';
  let {
    title,
    wide = false,
    span = 6,
    aside,
    children,
  }: { title: string; wide?: boolean; span?: number; aside?: Snippet; children: Snippet } = $props();
  const id = $derived(`p-${title.toLowerCase().replace(/[^a-z0-9]+/g, '-')}`);
</script>

<section class="panel" class:wide style:--span={wide ? 12 : span} aria-labelledby={id}>
  <header>
    <h2 {id}>{title}</h2>
    {#if aside}<div class="aside">{@render aside()}</div>{/if}
  </header>
  {@render children()}
</section>

<style>
  .panel {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: var(--s3) var(--s4) var(--s4);
    box-shadow: var(--shadow);
    min-width: 0;
    display: flex;
    flex-direction: column;
    gap: var(--s3);
  }
  .panel {
    grid-column: span var(--span, 6);
  }
  @media (max-width: 1100px) {
    .panel {
      grid-column: 1 / -1;
    }
  }
  header {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s3);
    flex-wrap: wrap;
  }
  h2 {
    margin: 0;
    font-size: var(--f-md);
    font-weight: 600;
    letter-spacing: 0.01em;
  }
  .aside {
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  @media (max-width: 560px) {
    .panel {
      padding: var(--s3);
    }
  }
</style>
