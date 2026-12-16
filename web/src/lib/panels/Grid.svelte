<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts" module>
  /** Below this window width: one column, no gridstack (and no drag). */
  export const NARROW_PX = 900;
</script>

<script lang="ts">
  // One tab's grid of panels over gridstack.js. Svelte renders the
  // panels; gridstack positions them and, only in edit mode, drags them
  // by the header and resizes them (outside edit mode the grid is static:
  // a slider drag on a touch screen never moves a panel). Moves and
  // resizes come back as the layout's x/y/w/h (`onplace`). Below 900 px
  // gridstack is not used: one column in reading order, each panel as
  // high as its content; crossing 900 px keeps every panel mounted (its
  // typed input and requests in flight stay). A panel can fill the tab
  // (maximise; Esc returns).
  //
  // Positions have one source: the layout (`tab.panels`). gridstack reads
  // a panel's place only from what `build` and `item` write from the
  // layout just before it does; Svelte writes no gridstack attribute
  // (gridstack writes its own back to the elements, so a second writer
  // would hand a rebuilt grid stale places).
  //
  // Stacking (the stage 0 overlay rule extended; web/README.md "The
  // emergency stop and overlays"): nothing a panel does covers the top
  // bar or the shell's banners. A maximised panel sits below both,
  // measured, and is placed again when a banner comes, goes or changes
  // size, and when the page scrolls. The grid is its own stacking context
  // (`isolation: isolate`), so whatever z-index gridstack gives a panel
  // (10000 while dragged) stays under the banners (z-index 40, sticky
  // under the bar), the menus and tooltips (50) and the top bar (10001);
  // the library's drag helper, outside the grid, is held at 30.
  import 'gridstack/dist/gridstack.min.css';
  import type { GridItemHTMLElement, GridStack, GridStackNode } from 'gridstack';
  import { onDestroy, onMount, untrack } from 'svelte';
  import type { App } from '../shell/app.svelte';
  import { availHeight, rowHeight } from './fit';
  import { cellsFor, readingOrder, type PanelPlace, type TabLayout } from './layout';
  import PanelFrame from './PanelFrame.svelte';
  import { panelDef } from './registry';

  let {
    app,
    tab,
    editing = false,
    onplace,
    onremove,
    ondrop,
    onpanel,
    onduplicate,
    oncopy,
    onmove,
    tabs = [],
  }: {
    app: App;
    tab: TabLayout;
    editing?: boolean;
    onplace?: (moves: { id: string; x: number; y: number; w: number; h: number }[]) => void;
    onremove?: (id: string) => void;
    /** A library item dropped on the grid. */
    ondrop?: (type: string, at: { x: number; y: number }) => void;
    /** A panel's view or options changed (outside edit mode too). */
    onpanel?: (id: string, change: Partial<Pick<PanelPlace, 'view' | 'options'>>) => void;
    /** Edit mode: a copy of a panel on this tab, or on another tab. */
    onduplicate?: (id: string) => void;
    oncopy?: (id: string, to: string) => void;
    /** Phone edit mode: a panel one place up or down the column. */
    onmove?: (id: string, dir: -1 | 1) => void;
    /** The other tabs (Copy to tab). */
    tabs?: { id: string; name: string }[];
  } = $props();

  let el = $state<HTMLElement | null>(null);
  let grid: GridStack | null = null;
  let narrow = $state(typeof window !== 'undefined' && window.innerWidth < NARROW_PX);
  let winH = $state(typeof window !== 'undefined' ? window.innerHeight : 800);
  let top = $state(0);
  let max = $state<string | null>(null);
  let maxBox = $state({ top: 0, left: 0, right: 0, bottom: 0 });

  const gap = $derived(tab.grid.gap);
  const fit = $derived(rowHeight(tab.grid.rows, availHeight(winH, top, narrow ? 80 : 16)));
  const rowPx = $derived(fit.px);
  const ordered = $derived(readingOrder(tab.panels));

  function measure() {
    winH = window.innerHeight;
    narrow = window.innerWidth < NARROW_PX;
    if (el) top = el.getBoundingClientRect().top + window.scrollY;
    if (max) maxBox = boxFor();
  }

  /** Where a maximised panel goes: the content area under the top bar
   *  and under the banners, never over either (the emergency stop and a
   *  fault or refusal stay in view). */
  function boxFor() {
    const bar = document.querySelector('[data-testid="top-bar"]')?.getBoundingClientRect();
    const banners = document.querySelector('[data-testid="banners"]')?.getBoundingClientRect();
    const content = el?.parentElement?.getBoundingClientRect();
    const tabs = narrow ? document.querySelector('[data-testid="tabs"]')?.getBoundingClientRect() : undefined;
    const under = Math.max(bar?.bottom ?? 0, banners && banners.height > 0 ? banners.bottom : 0);
    // The box starts right under the bar and the banners; its 8 px margin
    // is its own padding on the page's ground (`.max`), so nothing behind
    // it shows through a strip between the banners and the panel.
    return {
      top: under,
      left: content?.left ?? 0,
      right: window.innerWidth - (content?.right ?? window.innerWidth),
      bottom: tabs ? window.innerHeight - tabs.top : 0,
    };
  }

  function setMax(id: string, on: boolean) {
    max = on ? id : null;
    if (on) maxBox = boxFor();
  }

  /** A panel's place for gridstack, from the layout. */
  function spec(p: PanelPlace) {
    const c = tab.grid.columns;
    const m0 = panelDef(p.type)?.sizes.min ?? null;
    const min = m0 ? cellsFor(m0, tab.grid) : null;
    return { id: p.id, x: p.x, y: p.y, w: Math.min(p.w, c), h: p.h, minW: min ? Math.min(min.w, c) : 1, minH: min?.h ?? 1 };
  }

  /** gridstack's attributes and inline places of an element: gone (the
   *  one column), or written from the layout (just before gridstack
   *  reads them). */
  function clean(item: HTMLElement) {
    for (const a of ['gs-id', 'gs-x', 'gs-y', 'gs-w', 'gs-h', 'gs-min-w', 'gs-min-h', 'gs-max-w', 'gs-max-h']) item.removeAttribute(a);
    for (const s of ['top', 'left', 'right', 'width', 'height', '--gs-x', '--gs-y', '--gs-w', '--gs-h']) item.style.removeProperty(s);
  }
  function write(item: HTMLElement) {
    clean(item);
    const p = tab.panels.find((q) => q.id === item.dataset.panel);
    if (!p) return;
    const s = spec(p);
    item.setAttribute('gs-id', s.id);
    item.setAttribute('gs-x', String(s.x));
    item.setAttribute('gs-y', String(s.y));
    item.setAttribute('gs-w', String(s.w));
    item.setAttribute('gs-h', String(s.h));
    item.setAttribute('gs-min-w', String(s.minW));
    item.setAttribute('gs-min-h', String(s.minH));
  }
  const items = () => (el ? [...el.children].filter((c): c is HTMLElement => c instanceof HTMLElement && c.classList.contains('grid-stack-item')) : []);

  function moves(nodes: GridStackNode[]) {
    return nodes.filter((n) => n.id != null).map((n) => ({ id: String(n.id), x: n.x ?? 0, y: n.y ?? 0, w: n.w ?? 1, h: n.h ?? 1 }));
  }

  /** gridstack is loaded with the first grid (its own chunk: the other
   *  tabs do not need it). */
  let built = 0;
  async function build() {
    if (!el || narrow) return;
    const n = ++built;
    const { GridStack } = await import('gridstack');
    if (n !== built || !el || narrow) return;
    // The places gridstack reads: the layout's, now.
    for (const i of items()) write(i);
    const g = GridStack.init(
      {
        column: tab.grid.columns,
        cellHeight: rowPx,
        margin: gap / 2,
        mode: 'float',
        staticGrid: !editing,
        handle: '.panel-head',
        resizable: { handles: 'e,se,s,sw,w' },
        alwaysShowResizeHandle: true,
        animate: false,
        acceptWidgets: (e: Element) => e.classList.contains('lib-item'),
      },
      el,
    );
    if (!g) return;
    grid = g;
    // And held to them (gridstack never moved one on reading).
    sync(tab.panels.map((p) => spec(p)), tab.grid.columns);
    g.on('change', (_e: Event, nodes: GridStackNode[]) => {
      if (editing) onplace?.(moves(nodes));
    });
    g.on('dropped', (_e: Event, _prev: GridStackNode | undefined, n: GridStackNode) => {
      const type = n.el?.dataset.type;
      const at = { x: n.x ?? 0, y: n.y ?? 0 };
      // The clone gridstack made goes; the layout adds the panel.
      queueMicrotask(() => {
        if (n.el) grid?.removeWidget(n.el, true, false);
        if (type) ondrop?.(type, at);
      });
    });
  }

  function sync(want: { id: string; x: number; y: number; w: number; h: number }[], cols: number) {
    const g = grid;
    if (!g) return;
    if (g.getColumn() !== cols) {
      teardown();
      void build();
      return;
    }
    g.batchUpdate();
    for (const w of want) {
      const n = g.engine.nodes.find((q) => q.id === w.id);
      if (n?.el && (n.x !== w.x || n.y !== w.y || n.w !== w.w || n.h !== w.h)) g.update(n.el, { x: w.x, y: w.y, w: w.w, h: w.h });
    }
    g.batchUpdate(false);
  }

  function teardown() {
    built++;
    grid?.destroy(false);
    grid = null;
    // No place of gridstack's stays on an element (the one column, or the
    // next build writes the layout's).
    for (const i of items()) clean(i);
  }

  /** Each panel joins gridstack when it is added after the grid, at its
   *  place in the layout. */
  function item(node: HTMLElement) {
    queueMicrotask(() => {
      if (!grid || !node.isConnected || (node as GridItemHTMLElement).gridstackNode) return;
      const p = tab.panels.find((q) => q.id === node.dataset.panel);
      if (!p) return;
      clean(node);
      grid.makeWidget(node, spec(p));
    });
    return {
      destroy() {
        if (grid && (node as GridItemHTMLElement).gridstackNode) grid.removeWidget(node, false, false);
      },
    };
  }

  onMount(() => {
    measure();
    window.addEventListener('resize', measure);
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => measure());
    if (el?.parentElement) ro?.observe(el.parentElement);
    return () => {
      window.removeEventListener('resize', measure);
      ro?.disconnect();
    };
  });

  // gridstack follows the container: built when wide, gone when narrow.
  $effect(() => {
    void el;
    void narrow;
    untrack(() => {
      teardown();
      void build();
    });
  });
  onDestroy(teardown);

  // The layout changed from outside gridstack (Cancel, Reset, Import, the
  // column count): gridstack follows it. Its own moves come back equal.
  $effect(() => {
    const cols = tab.grid.columns;
    const want = tab.panels.map((p) => ({ id: p.id, x: p.x, y: p.y, w: Math.min(p.w, cols), h: p.h }));
    untrack(() => sync(want, cols));
  });
  $effect(() => {
    const s = !editing;
    untrack(() => grid?.setStatic(s));
  });
  $effect(() => {
    const px = rowPx;
    untrack(() => grid?.cellHeight(px));
  });
  $effect(() => {
    const m = gap / 2;
    untrack(() => grid?.margin(m));
  });
  // In fit mode the grid's top edge also moves when something above it
  // comes or goes (a banner, the edit bar): looked at twice a second.
  $effect(() => {
    if (tab.grid.rows.mode !== 'fit') return;
    const t = setInterval(() => {
      const y = el ? el.getBoundingClientRect().top + window.scrollY : top;
      if (Math.abs(y - top) >= 1) top = y;
    }, 500);
    return () => clearInterval(t);
  });
  // A maximised panel follows the banners (one comes, goes or grows) and
  // the page's scroll (the banners scroll with it until they stick under
  // the bar).
  $effect(() => {
    if (!max) return;
    const again = () => (maxBox = boxFor());
    const b = document.querySelector('[data-testid="banners"]');
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(again);
    if (b) ro?.observe(b);
    window.addEventListener('scroll', again, { passive: true });
    return () => {
      ro?.disconnect();
      window.removeEventListener('scroll', again);
    };
  });
  // Leaving the tab's layout (edit mode) restores a maximised panel.
  $effect(() => {
    if (editing) untrack(() => (max = null));
  });
</script>

<div
    class="kgrid"
    class:grid-stack={!narrow}
    class:one-col={narrow}
    class:editing
    class:fit={tab.grid.rows.mode === 'fit' && !fit.scrolls}
    bind:this={el}
    style:--gap={`${gap}px`}
    style:--row={`${rowPx}px`}
    style:--max-top={`${maxBox.top}px`}
    style:--max-left={`${maxBox.left}px`}
    style:--max-right={`${maxBox.right}px`}
    style:--max-bottom={`${maxBox.bottom}px`}
    data-testid="grid"
    data-columns={tab.grid.columns}
    data-row-px={rowPx}
  >
    {#each narrow ? ordered : tab.panels as p, i (p.id)}
      {@const def = panelDef(p.type)}
      <div
        class="grid-stack-item"
        class:max={max === p.id}
        style:--h={p.h}
        data-panel={p.id}
        use:item
      >
        <div class="grid-stack-item-content">
          <PanelFrame
            {app}
            {def}
            place={p}
            {editing}
            maximised={max === p.id}
            onmaximise={(on) => setMax(p.id, on)}
            onremove={() => onremove?.(p.id)}
            onduplicate={onduplicate && (() => onduplicate(p.id))}
            oncopy={oncopy && ((to) => oncopy(p.id, to))}
            {tabs}
            phone={narrow}
            onmove={narrow && editing && onmove ? (d) => onmove(p.id, d) : undefined}
            first={i === 0}
            last={i === tab.panels.length - 1}
            onview={(v) => onpanel?.(p.id, { view: v })}
            onoptions={(o) => onpanel?.(p.id, { options: o })}
          />
        </div>
      </div>
    {/each}
  </div>

<style>
  .kgrid.grid-stack {
    /* gridstack's margin is inside each cell: pull the outer half-gaps
       out so panels line up with the banner above. */
    margin: calc(var(--gap) / -2);
    min-height: 100px;
  }
  .kgrid.fit {
    overflow: hidden;
  }
  .kgrid :global(.grid-stack-item-content) {
    overflow: visible !important;
  }
  .one-col {
    display: flex;
    flex-direction: column;
    gap: var(--gap);
  }
  /* One column: each panel as high as its content, or its type's phone
     height (`PanelDef.phone`, set by the frame). */
  .one-col > .grid-stack-item {
    position: relative;
  }
  /* Everything a panel does is stacked inside the grid (its own stacking
     context): a maximised panel (25), one lifted to drag or resize
     (gridstack's 10000), a resize handle (100) never rise above the
     banners (40) or the top bar (10001), which are outside it. */
  .kgrid {
    isolation: isolate;
  }
  /* A maximised panel fills the content area under the top bar and the
     banners (never over either). */
  .kgrid > .grid-stack-item.max {
    position: fixed !important;
    top: var(--max-top) !important;
    left: var(--max-left) !important;
    right: var(--max-right) !important;
    bottom: var(--max-bottom) !important;
    width: auto !important;
    height: auto !important;
    z-index: 25;
  }
  .kgrid > .grid-stack-item.max {
    background: var(--bg);
  }
  .kgrid > .grid-stack-item.max > :global(.grid-stack-item-content) {
    position: absolute !important;
    inset: 8px !important;
  }
  /* Resize handles: visible in edit mode, in the accent. */
  .editing :global(.ui-resizable-handle) {
    opacity: 0.9;
  }
  .kgrid :global(.grid-stack-placeholder > .placeholder-content) {
    background: var(--accent-soft);
    border: 1px dashed var(--accent);
    border-radius: var(--panel-radius, var(--r));
  }
</style>
