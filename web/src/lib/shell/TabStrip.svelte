<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The tab strip: the layout's tabs shown (a hidden shipped tab only
  // while it is the one open), on the left (scrolls), along the top
  // (scrolls sideways, the open tab kept in view) or, below 900 px, a
  // bottom bar with the first BAR_TABS and "More" for the rest. A "+" at
  // the end makes a new tab (it opens edit mode on it). In edit mode the
  // tabs can be dragged into another order (Move left and right in the
  // edit bar do the same from the keyboard).
  import PlusIcon from '@lucide/svelte/icons/plus';
  import EllipsisIcon from '@lucide/svelte/icons/ellipsis';
  import * as Menu from '$lib/ui/dropdown-menu';
  import type { LayoutStore } from '../panels/store.svelte';
  import { moveTabTo } from '../panels/doc-ops';
  import type { Route } from '../../routes';

  /** Tabs in the bottom bar below 900 px before "More". */
  const BAR_TABS = 4;

  let { routes, current, layouts = null }: { routes: Route[]; current: Route; layouts?: LayoutStore | null } = $props();

  const shown = $derived(routes.filter((r) => !r.hidden || r === current));
  const more = $derived(shown.slice(BAR_TABS));
  const moreHasCurrent = $derived(more.includes(current));
  const editing = $derived(layouts?.editing ?? false);
  let nav = $state<HTMLElement | null>(null);
  let plus = $state<HTMLElement | null>(null);
  let dragging = $state<string | null>(null);
  let over = $state<string | null>(null);

  // Tabs past an edge of the top strip (K-880): that edge fades out, so
  // a strip that scrolls shows that it does.
  let edge = $state('');
  function edges() {
    const n = nav;
    if (!n) return;
    const l = n.scrollLeft > 2;
    const r = n.scrollLeft + n.clientWidth < n.scrollWidth - 2;
    edge = `${l ? 'l' : ''}${r ? 'r' : ''}`;
  }
  $effect(() => {
    const n = nav;
    if (!n) return;
    edges();
    n.addEventListener('scroll', edges, { passive: true });
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(edges);
    ro?.observe(n);
    return () => {
      n.removeEventListener('scroll', edges);
      ro?.disconnect();
    };
  });
  $effect(() => {
    void shown.length;
    queueMicrotask(edges);
  });

  // The open tab stays in view in a strip that scrolls.
  $effect(() => {
    void current;
    const a = nav?.querySelector<HTMLElement>('a[aria-current="page"]');
    if (a && typeof a.scrollIntoView === 'function') a.scrollIntoView({ block: 'nearest', inline: 'nearest' });
  });

  function newTab(anchor: HTMLElement | null) {
    if (!layouts) return;
    layouts.dialog = { kind: 'new', anchor };
  }

  function drop(before: string | null) {
    const id = dragging;
    dragging = null;
    over = null;
    if (!layouts || !id) return;
    layouts.apply((d) => moveTabTo(d, id, before));
  }
</script>

<nav class="tabs" aria-label="Tabs" data-testid="tabs" bind:this={nav} class:editing data-edge={edge || undefined}>
  {#each shown as r, i (r.path)}
    <a
      href={`#${r.path}`}
      aria-current={r === current ? 'page' : undefined}
      class:overflow={i >= BAR_TABS}
      class:over={over === r.layout && dragging !== r.layout}
      class:hiddentab={r.hidden}
      draggable={editing ? 'true' : undefined}
      title={r.hidden ? `${r.label} (hidden: Show it in the edit bar)` : r.label}
      ondragstart={(e) => {
        if (!editing) return;
        dragging = r.layout;
        e.dataTransfer?.setData('text/plain', r.layout);
        if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move';
      }}
      ondragover={(e) => {
        if (!dragging) return;
        e.preventDefault();
        over = r.layout;
      }}
      ondragleave={() => (over = over === r.layout ? null : over)}
      ondrop={(e) => {
        e.preventDefault();
        drop(r.layout);
      }}
      ondragend={() => ((dragging = null), (over = null))}
      data-testid="tab"
      data-tab={r.layout}
    >
      <r.icon class="ticon" aria-hidden="true" />
      <span class="tlabel">{r.label}</span>
    </a>
  {/each}
  {#if more.length}
    <Menu.Root>
      <Menu.Trigger class="more {moreHasCurrent ? 'cur' : ''}" aria-label={`More tabs (${more.length})`} data-testid="tabs-more">
        <EllipsisIcon class="ticon" aria-hidden="true" />
        <span class="tlabel">{moreHasCurrent ? current.label : 'More'}</span>
      </Menu.Trigger>
      <Menu.Content side="top" align="end" class="w-56" data-testid="tabs-more-menu">
        {#each more as r (r.path)}
          <Menu.Item onSelect={() => (location.hash = `#${r.path}`)} data-testid="tabs-more-item">
            <r.icon aria-hidden="true" />{r.label}{#if r === current}<span class="ml-auto text-xs text-text-3">open</span>{/if}
          </Menu.Item>
        {/each}
        {#if layouts}
          <Menu.Separator />
          <Menu.Item onSelect={() => newTab(null)} data-testid="tabs-more-new"><PlusIcon aria-hidden="true" />New tab…</Menu.Item>
        {/if}
      </Menu.Content>
    </Menu.Root>
  {/if}
  {#if layouts}
    <button
      class="newtab"
      class:dropend={dragging !== null}
      bind:this={plus}
      onclick={() => newTab(plus)}
      ondragover={(e) => {
        if (dragging) e.preventDefault();
      }}
      ondrop={(e) => {
        e.preventDefault();
        drop(null);
      }}
      title="Make a new tab (opens edit mode on it)"
      aria-label="New tab"
      data-testid="tab-new"
    >
      <PlusIcon class="ticon" aria-hidden="true" />
      <span class="tlabel">New tab</span>
    </button>
  {/if}
</nav>

<style>
  .tabs {
    grid-area: tabs;
    display: flex;
    flex-direction: column;
    gap: var(--s1);
    padding: 10px 6px;
    background: var(--surface);
    border-right: 1px solid var(--border);
    position: sticky;
    top: var(--bar-h);
    height: calc(100vh - var(--bar-h));
    overflow-y: auto;
    overscroll-behavior: contain;
  }
  .tabs a,
  .newtab,
  .tabs :global(.more) {
    display: flex;
    flex-direction: column;
    align-items: center;
    flex: none;
    gap: 3px;
    padding: 9px 2px;
    border-radius: var(--r);
    color: var(--text-2);
    font-size: 10.5px;
    font-weight: 500;
    text-decoration: none;
    text-align: center;
    background: transparent;
    border: 1px solid transparent;
    cursor: pointer;
    min-width: 0;
  }
  .tlabel {
    max-width: 100%;
    overflow-wrap: anywhere;
    line-height: 1.2;
  }
  /* In the rail a long name takes at most two lines, then an ellipsis
     (the whole name is the tab's title): one tab never fills the rail
     (stage 4 review finding 11). Below 900 px the rail is a row and the
     rule below keeps one line. */
  @media (min-width: 900px) {
    :global(.shell[data-tabs='left']) .tlabel {
      display: -webkit-box;
      -webkit-box-orient: vertical;
      -webkit-line-clamp: 2;
      line-clamp: 2;
      overflow: hidden;
    }
  }
  .tabs a:hover,
  .newtab:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .tabs a[aria-current='page'] {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .tabs a.hiddentab {
    font-style: italic;
  }
  .tabs a.over {
    box-shadow: inset 0 3px 0 var(--accent);
  }
  .editing a {
    cursor: grab;
    border: 1px dashed color-mix(in srgb, var(--accent) 35%, transparent);
  }
  .newtab {
    border: 1px dashed color-mix(in srgb, var(--accent) 60%, var(--border));
    color: var(--accent-text);
  }
  .newtab.dropend {
    background: var(--accent-soft);
  }
  /* "More" is the bottom bar's only. */
  .tabs :global(.more) {
    display: none;
  }
  .tabs :global(.ticon) {
    width: 20px;
    height: 20px;
    stroke-width: 1.8;
    flex: none;
  }

  /* Tabs along the top. */
  :global(.shell[data-tabs='top']) .tabs {
    flex-direction: row;
    gap: 2px;
    padding: 0 10px;
    height: auto;
    position: static;
    border-right: 0;
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
    overflow-y: hidden;
    scrollbar-width: thin;
  }
  :global(.shell[data-tabs='top']) .tabs[data-edge='r'] {
    mask-image: linear-gradient(to right, #000 calc(100% - 48px), transparent);
  }
  :global(.shell[data-tabs='top']) .tabs[data-edge='l'] {
    mask-image: linear-gradient(to left, #000 calc(100% - 48px), transparent);
  }
  :global(.shell[data-tabs='top']) .tabs[data-edge='lr'] {
    mask-image: linear-gradient(to right, transparent, #000 48px, #000 calc(100% - 48px), transparent);
  }
  :global(.shell[data-tabs='top']) .tabs a,
  :global(.shell[data-tabs='top']) .newtab {
    flex-direction: row;
    gap: 7px;
    padding: 11px 14px 10px;
    border-radius: 0;
    font-size: 13px;
    border: 0;
    border-bottom: 2px solid transparent;
    white-space: nowrap;
  }
  :global(.shell[data-tabs='top']) .newtab {
    margin: 6px 0 6px 6px;
    padding: 4px 10px;
    border: 1px dashed color-mix(in srgb, var(--accent) 60%, var(--border));
    border-radius: var(--radius-control);
  }
  :global(.shell[data-tabs='top']) .editing a {
    border: 0;
    border-bottom: 2px dashed color-mix(in srgb, var(--accent) 35%, transparent);
  }
  :global(.shell[data-tabs='top']) .tabs a:hover {
    background: transparent;
  }
  :global(.shell[data-tabs='top']) .tabs a[aria-current='page'] {
    background: transparent;
    color: var(--accent-text);
    border-bottom: 2px solid var(--accent);
    font-weight: 600;
  }
  :global(.shell[data-tabs='top']) .tabs a.over {
    box-shadow: inset 3px 0 0 var(--accent);
  }
  :global(.shell[data-tabs='top']) .tabs :global(.ticon) {
    width: 17px;
    height: 17px;
  }

  /* Below 900 px: a bottom tab bar, whatever the setting: the first tabs,
     then "More" with the rest and New tab. */
  @media (max-width: 899px) {
    .tabs,
    :global(.shell[data-tabs='top']) .tabs {
      position: fixed;
      left: 0;
      right: 0;
      bottom: 0;
      top: auto;
      height: auto;
      z-index: 30;
      flex-direction: row;
      justify-content: space-around;
      gap: 0;
      padding: 4px max(4px, env(safe-area-inset-right)) calc(4px + env(safe-area-inset-bottom)) max(4px, env(safe-area-inset-left));
      border-right: 0;
      border-bottom: 0;
      border-top: 1px solid var(--border);
      background: var(--surface);
      overflow: visible;
      mask-image: none !important;
    }
    .tabs a,
    .tabs :global(.more),
    :global(.shell[data-tabs='top']) .tabs a {
      flex: 1 1 0;
      flex-direction: column;
      gap: 2px;
      padding: 6px 2px;
      min-height: 48px;
      border-radius: var(--r);
      border: 0;
      font-size: 11px;
      white-space: nowrap;
    }
    .tlabel {
      overflow: hidden;
      text-overflow: ellipsis;
      white-space: nowrap;
    }
    .tabs a.overflow {
      display: none;
    }
    .tabs :global(.more) {
      display: flex;
    }
    .tabs :global(.more.cur),
    .tabs a[aria-current='page'],
    :global(.shell[data-tabs='top']) .tabs a[aria-current='page'] {
      background: var(--accent-soft);
      color: var(--accent-text);
      border: 0;
    }
    /* New tab is in "More" when there is one; else at the end. */
    .tabs:has(:global(.more)) .newtab {
      display: none;
    }
    .newtab,
    :global(.shell[data-tabs='top']) .newtab {
      flex: 0 0 auto;
      margin: 0;
      padding: 6px 8px;
      min-height: 48px;
      flex-direction: column;
      border-radius: var(--r);
      font-size: 11px;
    }
  }
</style>
