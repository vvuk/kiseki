<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- "Add": what the schema allows here, with a filter. Escape closes. -->
<script lang="ts">
  import PlusIcon from '@lucide/svelte/icons/plus';
  import type { Addable } from '../tree';

  let { label, items, disabled = false, onpick, testid = 'add' }: { label: string; items: Addable[]; disabled?: boolean; onpick: (a: Addable) => void; testid?: string } = $props();

  let open = $state(false);
  let q = $state('');
  let btn: HTMLButtonElement;
  let panel = $state<HTMLDivElement | null>(null);
  const shown = $derived(items.filter((i) => !q || i.name.includes(q.toLowerCase()) || i.help.toLowerCase().includes(q.toLowerCase())));
  const id = `add-${Math.random().toString(36).slice(2)}`;

  function close(refocus = true) {
    open = false;
    q = '';
    if (refocus) btn?.focus();
  }

  // The list is placed on the page (fixed), so a scrolling pane does not
  // cut it: below the button, or above when there is no room below.
  let place = $state({ top: 0, left: 0, maxH: 360 });
  function placeIt() {
    const r = btn.getBoundingClientRect();
    const w = Math.min(380, innerWidth * 0.86);
    const below = innerHeight - r.bottom - 12;
    const above = r.top - 12;
    const maxH = Math.max(160, Math.min(360, Math.max(below, above)));
    const top = below >= Math.min(240, maxH) || below >= above ? r.bottom + 6 : r.top - 6 - Math.min(maxH, 360);
    place = { top, left: Math.max(8, Math.min(r.left, innerWidth - w - 8)), maxH };
  }

  $effect(() => {
    if (!open) return;
    placeIt();
    addEventListener('resize', placeIt);
    addEventListener('scroll', placeIt, true);
    queueMicrotask(() => panel?.querySelector<HTMLElement>('input, button')?.focus());
    const out = (e: PointerEvent) => {
      if (panel && !panel.contains(e.target as Node) && e.target !== btn && !btn.contains(e.target as Node)) close(false);
    };
    addEventListener('pointerdown', out);
    return () => {
      removeEventListener('pointerdown', out);
      removeEventListener('resize', placeIt);
      removeEventListener('scroll', placeIt, true);
    };
  });
</script>

<div class="add">
  <button class="btn sm" bind:this={btn} {disabled} aria-expanded={open} aria-controls={id} onclick={() => (open ? close() : (open = true))} data-testid={testid}>
    <PlusIcon class="size-3.5" aria-hidden="true" />{label}
  </button>
  {#if open}
    <div
      class="panel"
      {id}
      bind:this={panel}
      role="dialog"
      aria-label={label}
      style:top={`${place.top}px`}
      style:left={`${place.left}px`}
      style:max-height={`${place.maxH}px`}
      tabindex="-1"
      onkeydown={(e) => {
        if (e.key === 'Escape') {
          e.stopPropagation();
          close();
        }
      }}
    >
      {#if items.length > 6}
        <input type="search" placeholder="Filter…" bind:value={q} aria-label="Filter" />
      {/if}
      <div class="hd">Allowed here</div>
      <ul>
        {#each shown as it (it.name)}
          <li>
            <button
              class="item"
              onclick={() => {
                close();
                onpick(it);
              }}
              data-testid="add-item"
              data-name={it.name}
            >
              <b>{it.name}</b><span class="small muted">{it.help || (it.kind === 'value' ? 'A value' : '')}</span>
            </button>
          </li>
        {:else}
          <li class="small dim none">{items.length ? 'Nothing matches.' : 'Nothing more may be added here (the schema lists no other child, or each is used once).'}</li>
        {/each}
      </ul>
    </div>
  {/if}
</div>

<style>
  .add {
    position: relative;
    display: inline-block;
  }
  .panel {
    position: fixed;
    z-index: 20;
    width: min(380px, 86vw);
    overflow: auto;
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--surface);
    box-shadow: var(--shadow-pop);
    padding: 6px;
  }
  .hd {
    font-size: 11px;
    color: var(--text-3);
    padding: 4px 8px;
    text-transform: uppercase;
    letter-spacing: 0.04em;
  }
  ul {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .item {
    display: flex;
    gap: 10px;
    width: 100%;
    text-align: left;
    padding: 7px 8px;
    border: 0;
    border-radius: var(--radius-control);
    background: transparent;
    cursor: pointer;
  }
  .item:hover,
  .item:focus-visible {
    background: var(--accent-soft);
  }
  .item b {
    min-width: 130px;
    font-family: var(--mono);
    font-weight: 500;
    font-size: 12.5px;
  }
  .none {
    padding: 6px 8px;
  }
  input {
    margin-bottom: 4px;
  }
</style>
