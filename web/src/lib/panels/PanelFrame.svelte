<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The frame around every panel: the header (the drag handle in edit
  // mode), the title and the panel's own line, "values not live", the
  // basic/advanced switch (only where a panel has both), maximise (Esc
  // returns), a menu, remove in edit mode, and an error boundary: a panel
  // that throws shows its error here and the rest of the tab keeps
  // working. The frame registers the panel type's wants while mounted.
  import { onDestroy, untrack } from 'svelte';
  import EllipsisIcon from '@lucide/svelte/icons/ellipsis';
  import Maximize2Icon from '@lucide/svelte/icons/maximize-2';
  import Minimize2Icon from '@lucide/svelte/icons/minimize-2';
  import XIcon from '@lucide/svelte/icons/x';
  import CopyIcon from '@lucide/svelte/icons/copy';
  import ChevronDownIcon from '@lucide/svelte/icons/chevron-down';
  import ArrowUpIcon from '@lucide/svelte/icons/arrow-up';
  import ArrowDownIcon from '@lucide/svelte/icons/arrow-down';
  import { collapsed } from './collapse.svelte';
  import { useTab } from './tab-context';
  import * as Menu from '$lib/ui/dropdown-menu';
  import { NO_OBJECTS } from '../api/objects';
  import { provideFault, type App } from '../shell/app.svelte';
  import { AsideSlot, fitAside, provideAside } from './aside-slot.svelte';
  import type { PanelPlace } from './layout';
  import { loadPanel, loadedPanel, type PanelDef } from './types';

  let {
    app,
    def,
    place,
    editing = false,
    maximised = false,
    onmaximise,
    onremove,
    onview,
    onoptions,
    onduplicate,
    oncopy,
    tabs = [],
    phone = false,
    onmove,
    first = false,
    last = false,
  }: {
    app: App;
    /** Null: a type this page does not know (kept, shown as a placeholder). */
    def: PanelDef | null;
    place: PanelPlace;
    editing?: boolean;
    maximised?: boolean;
    onmaximise?: (on: boolean) => void;
    onremove?: () => void;
    onview?: (v: 'basic' | 'advanced') => void;
    onoptions?: (o: Record<string, unknown>) => void;
    /** Edit mode: a copy below the panels of this tab, or of tab `to`. */
    onduplicate?: () => void;
    oncopy?: (to: string) => void;
    tabs?: { id: string; name: string }[];
    /** The one column below 900 px: a tap on the title folds the panel,
     *  the body takes its type's phone height (`PanelDef.phone`), and in
     *  edit mode it moves up and down instead of being dragged. */
    phone?: boolean;
    /** Phone edit mode: one place earlier (-1) or later (+1); null at an
     *  end. */
    onmove?: ((dir: -1 | 1) => void) | null;
    first?: boolean;
    last?: boolean;
  } = $props();

  const tabId = useTab();
  // Folded (phone only; kept per tab and panel in this browser). A
  // folded body stays mounted (typed text, a question, an upload live
  // on), only hidden: a panel that fetches (Camera) sees it off screen.
  const folded = $derived(phone && !maximised && collapsed.has(tabId, place.id));
  const phoneH = $derived(phone && !maximised ? (def?.phone ?? null) : null);

  const aside = new AsideSlot();
  // A failed load of the panel's code: Retry imports again.
  let loadTry = $state(0);
  provideAside(aside);
  // A part the panel attached (a model's connection callback) that threw:
  // shown here like an error of the panel's own rendering.
  let fault = $state<{ e: unknown } | null>(null);
  provideFault((e) => (fault = { e }));

  // The panel's wants, for as long as it is mounted (a frame's type and
  // connection never change: the grid keys frames by panel id).
  const detach = untrack(() => (def ? app.attach({}, def.want) : () => {}));
  onDestroy(() => detach());
  // What the panel may read: its want's objects, complete or absent.
  const objs = $derived(def ? app.objs.narrow(def.want) : NO_OBJECTS);

  // The title has priority in the header. It never shrinks while the
  // frame is not "squeezed" (a flex item that may shrink takes a sliver
  // of any shortage, and a sliver is enough for an ellipsis); the panel's
  // own line (the aside) takes the shortage and is hidden once it is cut
  // below 40 px. If the header still overflows, the frame is squeezed:
  // the aside and the Basic/Advanced switch leave the header (the menu
  // has the same choice) and only then may the title shrink. They come
  // back once the header is wide enough for all of them.
  let headEl = $state<HTMLElement | null>(null);
  let squeezed = $state(false);
  let asideOff = $state(false);
  /** The switch's width when last shown (it is measured while shown). */
  let switchW = 0;
  /** Lay the header out by its parts' widths (no feedback loop: what is
   *  measured does not depend on what is hidden). */
  function fitHead() {
    const h = headEl;
    if (!h) return;
    const cs = getComputedStyle(h);
    const gap = parseFloat(cs.columnGap) || 0;
    const room = h.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
    const t = h.querySelector<HTMLElement>('h2');
    if (!t) return;
    // The title uncut: a hidden copy laid out alone.
    const c = t.cloneNode(true) as HTMLElement;
    c.removeAttribute('id');
    c.dataset.measure = '';
    c.style.cssText = 'position:absolute;visibility:hidden;width:auto;max-width:none;min-width:0;flex:none;left:0;top:0';
    h.appendChild(c);
    const titleW = c.getBoundingClientRect().width;
    c.remove();
    const sw = h.querySelector<HTMLElement>('.switch');
    if (sw && sw.offsetWidth > 0) switchW = sw.offsetWidth;
    let fixed = 0;
    let parts = 1;
    for (const el of h.children) {
      const e = el as HTMLElement;
      if (e === t || e.classList.contains('aside') || e.classList.contains('spacer') || e.classList.contains('switch')) continue;
      if (!e.offsetWidth) continue;
      fixed += e.getBoundingClientRect().width;
      parts++;
    }
    const withSwitch = titleW + fixed + (sw && !phone ? switchW + gap : 0) + gap * (parts - 1);
    squeezed = withSwitch > room + 0.5;
    // The aside shows only with at least 40 px of room (else "3 …"), and
    // only whole items of it: those that do not fit leave from the end.
    const free = room - withSwitch - gap;
    asideOff = squeezed || free < 40 || !fitAside(h.querySelector<HTMLElement>(':scope > .aside'));
  }
  $effect(() => {
    const h = headEl;
    if (!h || typeof ResizeObserver !== 'function') return;
    const ro = new ResizeObserver(() => fitHead());
    ro.observe(h);
    for (const c of h.children) if (!c.classList.contains('aside') && !c.classList.contains('spacer')) ro.observe(c);
    // The aside's values change every second: measure again when its
    // content changes (what fitAside hides settles in one pass).
    // (Not for the title's measuring copy, added and removed by fitHead.)
    const copy = (n: Node) => n instanceof HTMLElement && n.dataset.measure !== undefined;
    const mo =
      typeof MutationObserver === 'function'
        ? new MutationObserver((rs) => {
            if (rs.some((r) => ![...r.addedNodes, ...r.removedNodes].every(copy) || r.type === 'characterData')) queueMicrotask(fitHead);
          })
        : null;
    mo?.observe(h, { childList: true, subtree: true, characterData: true });
    return () => {
      ro.disconnect();
      mo?.disconnect();
    };
  });
  $effect(() => {
    // The title or the aside's content changed: measure again.
    void title;
    void aside.snippet;
    queueMicrotask(fitHead);
  });
  let bw = $state(0);
  let bh = $state(0);
  const size = $derived({ w: place.w, h: place.h, px: { w: bw, h: bh } });
  const options = $derived({ ...(def?.defaults ?? {}), ...place.options });
  const title = $derived(def?.title ?? `Unknown panel: ${place.type}`);

  // Removing a panel whose controls run something (a calibration):
  // refused, with the reason, until it ends; the edit stays open.
  let notRemoved = $state<string | null>(null);
  const busy = $derived(editing && def?.busy ? def.busy(objs, app) : null);
  $effect(() => {
    if (busy === null) notRemoved = null;
  });
  function remove() {
    if (busy) notRemoved = `Not removed: ${busy}. End it first (the panel's own controls), then remove the panel.`;
    else onremove?.();
  }
  const headId = $derived(`ph-${place.id}`);

  function key(e: KeyboardEvent) {
    // An Esc something in the panel took (an open menu, the console line).
    if (e.defaultPrevented) return;
    if (maximised && e.key === 'Escape') onmaximise?.(false);
  }
</script>

<svelte:window onkeydown={key} />

<section class="frame" class:editing class:phone={phone && !maximised} class:folded aria-labelledby={headId} data-testid="panel" data-type={place.type} data-id={place.id}>
  <header class="panel-head" class:squeezed class:asideoff={asideOff} bind:this={headEl} data-testid="panel-head" data-squeezed={squeezed ? 'true' : undefined}>
    {#if phone && !maximised}
      <h2 id={headId} title={title}>
        <button class="fold" aria-expanded={!folded} onclick={() => collapsed.set(tabId, place.id, !folded)} data-testid="panel-fold">
          <ChevronDownIcon class="size-4 chev" aria-hidden="true" /><span class="tname">{title}</span><span class="sr-only">{folded ? ' (folded: show)' : ''}</span>
        </button>
      </h2>
    {:else}
      <h2 id={headId} title={title}>{title}</h2>
    {/if}
    {#if aside.snippet}<div class="aside">{@render aside.snippet()}</div>{/if}
    <span class="spacer"></span>
    {#if def && !def.ownFeed && !app.panelsLive}
      <span class="stale" role="status" title={app.staleWhy ?? ''} data-testid="panel-stale">values not live</span>
    {/if}
    {#if aside.actions && !editing && !folded}<div class="head-actions">{@render aside.actions()}</div>{/if}
    {#if def?.hasAdvanced}
      <div class="switch" role="radiogroup" aria-label="View">
        <button role="radio" aria-checked={place.view === 'basic'} onclick={() => onview?.('basic')}>Basic</button>
        <button role="radio" aria-checked={place.view === 'advanced'} onclick={() => onview?.('advanced')}>Advanced</button>
      </div>
    {/if}
    {#if editing}
      {#if phone && onmove !== undefined}
        <button class="icon" onclick={() => onmove?.(-1)} disabled={!onmove || first} aria-label={`Move ${title} up`} title="Earlier in the column" data-testid="panel-up"><ArrowUpIcon class="size-4" aria-hidden="true" /></button>
        <button class="icon" onclick={() => onmove?.(1)} disabled={!onmove || last} aria-label={`Move ${title} down`} title="Later in the column" data-testid="panel-down"><ArrowDownIcon class="size-4" aria-hidden="true" /></button>
      {/if}
      {#if onduplicate || oncopy}
        <Menu.Root>
          <Menu.Trigger class="icon" aria-label={`${title}: copy`} data-testid="panel-edit-menu"><CopyIcon class="size-4" aria-hidden="true" /></Menu.Trigger>
          <Menu.Content align="end" class="w-56">
            {#if onduplicate}<Menu.Item onSelect={() => onduplicate?.()} data-testid="panel-duplicate">Duplicate on this tab</Menu.Item>{/if}
            {#if oncopy && tabs.length}
              <Menu.Separator />
              <Menu.Label class="text-xs font-normal text-text-3">Copy to tab</Menu.Label>
              {#each tabs as t (t.id)}
                <Menu.Item onSelect={() => oncopy?.(t.id)} data-testid="panel-copy-to" data-to={t.id}>{t.name}</Menu.Item>
              {/each}
            {/if}
          </Menu.Content>
        </Menu.Root>
      {/if}
      <button class="icon" onclick={remove} title="Remove this panel from the tab" aria-label={`Remove ${title}`} data-testid="panel-remove">
        <XIcon class="size-4" aria-hidden="true" />
      </button>
    {:else}
      <button
        class="icon"
        onclick={() => onmaximise?.(!maximised)}
        title={maximised ? 'Back to the tab (Esc)' : 'Fill the tab with this panel (Esc returns)'}
        aria-label={maximised ? `Restore ${title}` : `Maximise ${title}`}
        data-testid="panel-maximise"
      >
        {#if maximised}<Minimize2Icon class="size-4" aria-hidden="true" />{:else}<Maximize2Icon class="size-4" aria-hidden="true" />{/if}
      </button>
      <Menu.Root>
        <Menu.Trigger class="icon" aria-label={`${title}: menu`} data-testid="panel-menu"><EllipsisIcon class="size-4" aria-hidden="true" /></Menu.Trigger>
        <Menu.Content align="end" class="w-52">
          <Menu.Item onSelect={() => onmaximise?.(!maximised)}>{maximised ? 'Back to the tab' : 'Maximise'}</Menu.Item>
          {#if def?.hasAdvanced}
            <Menu.Item onSelect={() => onview?.(place.view === 'basic' ? 'advanced' : 'basic')}>{place.view === 'basic' ? 'Advanced view' : 'Basic view'}</Menu.Item>
          {/if}
          <Menu.Separator />
          <Menu.Label class="text-xs font-normal text-text-3">Edit layout to move, resize or remove</Menu.Label>
        </Menu.Content>
      </Menu.Root>
    {/if}
  </header>
  {#if notRemoved}<p class="notremoved" role="alert" data-testid="panel-not-removed">{notRemoved}</p>{/if}
  <div
    class="body"
    bind:clientWidth={bw}
    bind:clientHeight={bh}
    hidden={folded}
    style:height={phoneH && 'fill' in phoneH ? `${phoneH.fill}px` : null}
    style:max-height={phoneH && 'cap' in phoneH ? `${phoneH.cap}px` : null}
    data-phone={phoneH ? ('fill' in phoneH ? 'fill' : 'cap') : undefined}
  >
    {#if def && fault}
      <div class="broken" role="alert" data-testid="panel-error">
        <p><b>This panel stopped:</b> {fault.e instanceof Error ? fault.e.message : String(fault.e)}</p>
        <p class="muted">The rest of the tab works. Reload the page or try again.</p>
        <button onclick={() => (fault = null)}>Try again</button>
      </div>
    {:else if def}
      <svelte:boundary onerror={(e) => console.error(`panel ${place.type}:`, e)}>
        {@const Ready = loadedPanel(def)}
        {#if Ready}
          <Ready {app} {objs} view={place.view} {options} setOptions={(o) => onoptions?.(o)} {size} />
        {:else}
          {#key loadTry}
          {#await loadPanel(def)}
            <p class="muted" role="status">Loading {title}…</p>
          {:then C}
            <C {app} {objs} view={place.view} {options} setOptions={(o) => onoptions?.(o)} {size} />
          {:catch e}
            <div class="broken" role="alert" data-testid="panel-error">
              <p><b>This panel did not load:</b> {e instanceof Error ? e.message : String(e)}</p>
              <p class="muted">The printer did not send its code (is it still reachable?).</p>
              <div class="row"><button onclick={() => loadTry++} data-testid="panel-retry">Retry</button><button onclick={() => location.reload()}>Reload the page</button></div>
            </div>
          {/await}
          {/key}
        {/if}
        {#snippet failed(error, reset)}
          <div class="broken" role="alert" data-testid="panel-error">
            <p><b>This panel stopped:</b> {error instanceof Error ? error.message : String(error)}</p>
            <p class="muted">The rest of the tab works. Reload the page or try again.</p>
            <button onclick={reset}>Try again</button>
          </div>
        {/snippet}
      </svelte:boundary>
    {:else}
      <div class="unknown" data-testid="panel-unknown">
        <p>This page does not know the panel type <code>{place.type}</code> (a newer version's?).</p>
        <p class="muted">It stays in the layout as it is; remove it in edit mode if it is not wanted.</p>
      </div>
    {/if}
  </div>
</section>

<style>
  .notremoved {
    margin: 0;
    padding: 4px 10px;
    font-size: var(--f-sm);
    color: var(--fault);
    background: var(--surface);
  }
  .frame.phone {
    height: auto;
  }
  .frame {
    /* The header's own width decides what it keeps (the view switch goes
       to the menu in a narrow panel). */
    container: frame / inline-size;
    height: 100%;
    display: flex;
    flex-direction: column;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--panel-radius, var(--r));
    box-shadow: var(--shadow);
    min-width: 0;
    overflow: hidden;
  }
  .frame.editing {
    border-style: dashed;
    border-color: color-mix(in srgb, var(--accent) 55%, var(--border));
  }
  header {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 6px var(--s2) 6px var(--s4);
    min-height: 40px;
    border-bottom: 1px solid var(--grid);
    flex: none;
    min-width: 0;
  }
  .editing header {
    cursor: move;
    background: var(--accent-soft);
    touch-action: none;
  }
  /* The one column: nothing drags, the page scrolls from the header. */
  .phone.editing header {
    cursor: default;
    touch-action: manipulation;
  }
  .folded header {
    border-bottom: 0;
  }
  .body[hidden] {
    display: none;
  }
  .fold {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    margin: -4px 0 -4px -6px;
    padding: 0 6px;
    border: 0;
    border-radius: 6px;
    background: transparent;
    color: inherit;
    font: inherit;
    cursor: pointer;
    min-width: 0;
    touch-action: manipulation;
  }
  .fold .tname {
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  /* The title is a button on a phone: it shrinks as a flex item (with
     its ellipsis) only once the header is squeezed. */
  .phone h2 {
    display: flex;
  }
  /* The view switch is the menu's on a phone (Basic view / Advanced
     view): the title keeps the room. */
  .phone .switch {
    display: none;
  }
  .fold :global(.chev) {
    flex: none;
    color: var(--text-3);
    transition: transform 0.15s;
  }
  .fold[aria-expanded='false'] :global(.chev) {
    transform: rotate(-90deg);
  }
  .sr-only {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip-path: inset(50%);
    white-space: nowrap;
  }
  header :global(.icon:disabled) {
    opacity: 0.35;
    cursor: default;
  }
  h2 {
    margin: 0;
    font-size: var(--f-md);
    font-weight: 600;
    letter-spacing: 0.01em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    /* Never shrinks until the frame is squeezed (the line and the switch
       gone); then with an ellipsis. The buttons never shrink, so the
       menu keeps its place in a narrow frame. */
    flex: 0 0 auto;
    min-width: 0;
  }
  .aside {
    font-size: var(--f-sm);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    /* Whole items or none (fitAside): nothing is cut inside one. */
    text-overflow: clip;
    min-width: 0;
    /* Gives way long before the title does. */
    flex: 0 1000 auto;
  }
  .aside :global(*) {
    min-width: 0;
    flex-wrap: nowrap !important;
  }
  .aside :global([data-aside-cut]) {
    display: none !important;
  }
  .squeezed .aside,
  .squeezed .switch,
  .asideoff .aside {
    display: none;
  }
  .squeezed h2 {
    flex-shrink: 1;
  }
  .spacer {
    flex: 1;
  }
  .head-actions {
    display: inline-flex;
    flex: none;
  }
  .stale {
    font-size: 11px;
    padding: 1px 7px;
    border-radius: 999px;
    border: 1px solid color-mix(in srgb, var(--warn) 50%, var(--border));
    color: var(--warn);
    white-space: nowrap;
    flex: none;
  }
  .switch {
    display: inline-flex;
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    overflow: hidden;
    flex: none;
  }
  .switch button {
    border: 0;
    background: transparent;
    padding: 2px 8px;
    font: inherit;
    font-size: 12px;
    color: var(--text-2);
    cursor: pointer;
  }
  .switch button[aria-checked='true'] {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  header :global(.icon) {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 28px;
    height: 28px;
    border-radius: 6px;
    border: 0;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
    flex: none;
  }
  header :global(.icon:hover),
  header :global(.icon[aria-expanded='true']) {
    background: var(--surface-2);
    color: var(--text);
  }
  /* Fingers: the header's buttons 40 px where the pointer is coarse (after the
     base rule, which would win otherwise). */
  @media (pointer: coarse) {
    header :global(.icon) {
      width: 40px;
      height: 40px;
    }
    .fold {
      min-height: 40px;
    }
  }
  @container frame (max-width: 300px) {
    .switch {
      display: none;
    }
  }
  .body {
    flex: 1 1 auto;
    min-height: 0;
    overflow: auto;
    /* A body taller than its panel scrolls, and says so: a shade at the
       edge with more beyond it (covers that scroll with the content hide
       it at either end; phones and some desktops show no scrollbar). */
    background:
      linear-gradient(var(--surface) 40%, transparent) center top / 100% 28px no-repeat local,
      linear-gradient(transparent, var(--surface) 60%) center bottom / 100% 28px no-repeat local,
      radial-gradient(farthest-side at 50% 0, color-mix(in srgb, var(--text) 40%, transparent), transparent) center top / 100% 14px no-repeat scroll,
      radial-gradient(farthest-side at 50% 100%, color-mix(in srgb, var(--text) 40%, transparent), transparent) center bottom / 100% 14px no-repeat scroll,
      var(--surface);
    padding: var(--s3) var(--s4) var(--s4);
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    container: panel / inline-size;
  }
  .broken,
  .unknown {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    font-size: var(--f-sm);
  }
  .broken p,
  .unknown p {
    margin: 0;
  }
  .broken {
    color: var(--fault);
  }
  .muted {
    color: var(--text-3);
  }
  .broken button {
    align-self: flex-start;
    font: inherit;
    border: 1px solid var(--border);
    border-radius: 6px;
    background: var(--surface);
    color: var(--text);
    min-height: var(--control-h);
    padding: 0 10px;
    cursor: pointer;
  }
  .broken .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  @media (max-width: 560px) {
    header {
      padding-left: var(--s3);
    }
    .body {
      padding: var(--s3);
    }
  }
</style>
