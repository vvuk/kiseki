<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The tree of the draft: one row per node (`name "arg" key=value`),
     bodies collapsed until opened, error and warning marks. Keyboard: Up
     and Down move, Right opens, Left closes or goes to the parent, Home and
     End, Enter or Space selects. -->
<script lang="ts">
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import type { Row } from '../tree';

  let {
    rows,
    selected,
    onselect,
    ontoggle,
  }: { rows: Row[]; selected: string | null; onselect: (r: Row) => void; ontoggle: (r: Row, open?: boolean) => void } = $props();

  let focusKey = $state<string | null>(null);
  const tabKey = $derived(rows.some((r) => r.key === focusKey) ? focusKey : rows.some((r) => r.key === selected) ? selected : (rows[0]?.key ?? null));
  let list: HTMLUListElement;

  function focusRow(k: string) {
    focusKey = k;
    queueMicrotask(() => list?.querySelector<HTMLElement>(`[data-key="${k}"]`)?.focus());
  }

  function key(e: KeyboardEvent, r: Row, i: number) {
    let to: Row | undefined;
    switch (e.key) {
      case 'ArrowDown':
        to = rows[i + 1];
        break;
      case 'ArrowUp':
        to = rows[i - 1];
        break;
      case 'Home':
        to = rows[0];
        break;
      case 'End':
        to = rows[rows.length - 1];
        break;
      case 'ArrowRight':
        if (r.parent && !r.expanded) ontoggle(r, true);
        else if (r.expanded) to = rows[i + 1];
        break;
      case 'ArrowLeft':
        if (r.expanded) ontoggle(r, false);
        else if (r.depth > 0) to = rows.slice(0, i).reverse().find((x) => x.depth === r.depth - 1);
        break;
      case 'Enter':
      case ' ':
        onselect(r);
        break;
      default:
        return;
    }
    e.preventDefault();
    if (to) focusRow(to.key);
  }
</script>

<ul class="tree" role="tree" aria-label="Nodes of the file" bind:this={list} data-testid="tree">
  {#each rows as r, i (r.key)}
    <li
      role="treeitem"
      aria-level={r.depth + 1}
      aria-selected={r.key === selected}
      aria-expanded={r.parent ? r.expanded : undefined}
      tabindex={r.key === tabKey ? 0 : -1}
      data-key={r.key}
      class:sel={r.key === selected}
      class:value={r.value}
      style:padding-left={`${6 + r.depth * 16}px`}
      onclick={() => {
        focusKey = r.key;
        onselect(r);
      }}
      onkeydown={(e) => key(e, r, i)}
      data-testid="tree-row"
    >
      {#if r.parent}
        <button
          class="tw"
          class:open={r.expanded}
          tabindex="-1"
          aria-hidden="true"
          onclick={(e) => {
            e.stopPropagation();
            ontoggle(r);
          }}><ChevronRight class="size-3.5" /></button
        >
      {:else}
        <span class="tw"></span>
      {/if}
      <span class="nm">{r.label.name}</span>
      {#if r.label.rest}<span class="rest">{r.label.rest}</span>{/if}
      {#if r.marks.errors}<span class="mk e" title={`${r.marks.errors} error(s)`} aria-label={`${r.marks.errors} error(s)`}>●</span>{:else if r.marks.warnings}<span
          class="mk w"
          title={`${r.marks.warnings} warning(s)`}
          aria-label={`${r.marks.warnings} warning(s)`}>●</span
        >{/if}
    </li>
  {/each}
</ul>

<style>
  .tree {
    list-style: none;
    margin: 0;
    padding: 0;
    font-family: var(--mono);
    font-size: 12.5px;
  }
  li {
    display: flex;
    align-items: center;
    gap: 4px;
    padding: 3px 6px;
    border-radius: 5px;
    white-space: nowrap;
    overflow: hidden;
    cursor: pointer;
    min-height: 26px;
  }
  li:hover {
    background: var(--surface-2);
  }
  li.sel {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  li.value .nm {
    font-weight: 400;
    color: var(--text-2);
  }
  li.sel.value .nm {
    color: var(--accent-text);
  }
  .nm {
    font-weight: 600;
    flex: none;
  }
  .rest {
    color: var(--text-3);
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  li.sel .rest {
    color: inherit;
    opacity: 0.85;
  }
  .tw {
    flex: none;
    width: 18px;
    height: 18px;
    display: inline-grid;
    place-items: center;
    border: 0;
    background: transparent;
    padding: 0;
    color: var(--text-3);
    cursor: pointer;
  }
  .tw :global(svg) {
    transition: transform 0.12s;
  }
  .tw.open :global(svg) {
    transform: rotate(90deg);
  }
  .mk {
    flex: none;
    margin-left: 2px;
    font-size: 11px;
  }
  .mk.e {
    color: var(--fault);
  }
  .mk.w {
    color: var(--warn);
  }
  @media (pointer: coarse) {
    li {
      min-height: 36px;
    }
  }
</style>
