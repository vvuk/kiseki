<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts" generics="T">
  // A part of the page loaded on demand (`chunk.ts`): "Loading …" while
  // it comes (shown only after a moment, so a fast load does not flash),
  // and on a failure what failed with Retry and Reload (a browser may
  // keep a failed import: a reload always fetches again). `floating`: a
  // box that would open over the page (settings, a dialog) shows these
  // lines in a small box under the top bar and the banners, never over
  // them; otherwise in place. `closer`: a button of the owner's instead
  // of Close (class `b`).
  import type { Snippet } from 'svelte';
  import { onMount } from 'svelte';
  import type { Chunk } from './chunk';
  import { followClearTop } from './clear-top';

  let {
    load,
    what,
    floating = false,
    onclose,
    closer,
    onready,
    children,
  }: { load: Chunk<T>; what: string; floating?: boolean; onclose?: () => void; closer?: Snippet; onready?: () => void; children: Snippet<[T]> } = $props();

  let attempt = $state(0);
  const ready = $derived((void attempt, load.loaded()));
  const p = $derived((void attempt, ready ? null : load()));
  // Tell the page once the part is there (also after a Retry).
  $effect(() => {
    const q = p;
    if (ready) onready?.();
    else
      q?.then(
        () => onready?.(),
        () => {},
      );
  });
  let slow = $state(false);
  let top = $state(64);
  onMount(() => {
    const t = setTimeout(() => (slow = true), 300);
    const stop = floating ? followClearTop((v) => (top = v + 8)) : () => {};
    return () => {
      clearTimeout(t);
      stop();
    };
  });
</script>

{#if ready}
  {@render children(ready)}
{:else if p}
  {#await p}
    {#if slow}<p class="lazy" class:floating style:top={floating ? `${top}px` : undefined} role="status" data-testid="lazy-loading">Loading {what}…</p>{/if}
  {:then m}
    {@render children(m)}
  {:catch}
    <div class="lazy failed" class:floating style:top={floating ? `${top}px` : undefined} role="alert" data-testid="lazy-failed">
      <p>Could not load {what}: the printer did not send it (is it still reachable?).</p>
      <div class="acts">
        <button class="b" onclick={() => attempt++} data-testid="lazy-retry">Retry</button>
        <button class="b" onclick={() => location.reload()}>Reload the page</button>
        {#if closer}{@render closer()}{:else if onclose}<button class="b" onclick={onclose} data-testid="lazy-close">Close</button>{/if}
      </div>
    </div>
  {/await}
{/if}

<style>
  .lazy {
    margin: 0;
    padding: var(--s2) var(--s3);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .floating {
    position: fixed;
    right: max(12px, env(safe-area-inset-right));
    z-index: 40;
    max-width: min(360px, calc(100vw - 24px));
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--radius-panel, 10px);
    box-shadow: var(--shadow-pop, 0 8px 24px rgb(0 0 0 / 0.25));
  }
  .failed {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    color: var(--text);
    /* The same box as other failure states, in place and floating: a
       fault-tinted surface in a fault-toned frame. */
    margin: var(--s2) 0;
    background: var(--danger-bg);
    border: 1px solid color-mix(in srgb, var(--fault) 50%, var(--border));
    border-radius: var(--radius-panel, 10px);
  }
  .failed.floating {
    margin: 0;
  }
  .failed p {
    margin: 0;
  }
  .acts {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  .acts :global(.b) {
    height: var(--control-h);
    padding: 0 12px;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface-2);
    color: var(--text);
    font: inherit;
    font-weight: 500;
    cursor: pointer;
  }
</style>
