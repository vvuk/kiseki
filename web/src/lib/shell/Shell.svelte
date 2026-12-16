<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The frame around every tab: the top bar, the tabs (on the left or
  // along the top; a bottom bar below 900 px) and the banners over the
  // active tab's content.
  //
  // Stacking: the top bar is above everything (z-index 10001); the
  // banners stick under it (z-index 40) so a fault or a refusal stays in
  // view while the tab scrolls, above anything a panel does (the grid is
  // its own stacking context, `Grid.svelte`) and under the menus and
  // tooltips (50). Nothing a panel does covers the bar or the banners.
  import type { Snippet } from 'svelte';
  import * as Tooltip from '$lib/ui/tooltip';
  import TopBar from './TopBar.svelte';
  import Banner from './Banner.svelte';
  import TabStrip from './TabStrip.svelte';
  import Lazy from './Lazy.svelte';
  import FirstRun from './FirstRun.svelte';
  import { keysHelpChunk, tabDialogChunk } from './chunk';
  import { SETTINGS_EVENT, shortcutListener } from './shortcuts';
  import type { App } from './app.svelte';
  import type { Prefs } from './prefs.svelte';
  import type { Theme } from '../theme.svelte';
  import type { Auth } from '../auth.svelte';
  import type { LayoutStore } from '../panels/store.svelte';
  import type { Route } from '../../routes';

  let {
    app,
    theme,
    prefs,
    auth,
    layouts = null,
    routes,
    current,
    children,
  }: { app: App; theme: Theme; prefs: Prefs; auth: Auth; layouts?: LayoutStore | null; routes: Route[]; current: Route; children: Snippet } = $props();

  // The top bar's height as drawn (it can wrap on a narrow window): the
  // banners stick right under it.
  let barH = $state(0);
  $effect(() => {
    const bar = document.querySelector('[data-testid="top-bar"]');
    if (!bar) return;
    const read = () => (barH = bar.getBoundingClientRect().height);
    read();
    if (typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(read);
    ro.observe(bar);
    return () => ro.disconnect();
  });

  // The keyboard shortcuts (`shortcuts.ts`): page actions only; none
  // sends a request.
  let help = $state(false);
  const shown = $derived(routes.filter((r) => !r.hidden));
  $effect(() => {
    const listener = shortcutListener({
      on: () => prefs.shortcuts && !auth.needed,
      tab: (n) => {
        const r = shown[n - 1];
        if (!r) return false;
        location.hash = `#${r.path}`;
        return true;
      },
      edit: () => {
        if (!layouts || !current.layout) return;
        if (!layouts.editing) layouts.edit(current.layout);
        else if (!layouts.dirty) layouts.cancel();
        // Unsaved changes: the choice is the edit bar's (Save or Cancel).
        else document.querySelector<HTMLElement>('[data-testid="layout-save"]')?.focus();
      },
      settings: () => window.dispatchEvent(new CustomEvent(SETTINGS_EVENT)),
      console: () => {
        const f = document.querySelector<HTMLInputElement>('.content input[aria-label="G-code line"]:not(:disabled)');
        f?.focus();
        return !!f;
      },
      scheme: () => theme.toggle(),
      help: () => (help = true),
    });
    window.addEventListener('keydown', listener, true);
    return () => window.removeEventListener('keydown', listener, true);
  });
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="shell" data-tabs={prefs.tabs} data-testid="shell" style:--bar-real={barH ? `${barH}px` : null}>
    <TopBar {app} {theme} {prefs} {auth} {layouts} layoutTab={auth.needed ? null : (current.layout ?? null)} />
    <TabStrip {routes} {current} {layouts} />
    <main class="content">
      <h1 class="sr-only">{current.label}</h1>
      <div class="banners" data-testid="banners"><Banner {app} /></div>
      <Banner {app} part="flow" />
      {#if !prefs.hintSeen && !auth.needed}<FirstRun {prefs} />{/if}
      {@render children()}
    </main>
  </div>
  {#if help}
    <Lazy load={keysHelpChunk} what="the keyboard help" floating onclose={() => (help = false)}>
      {#snippet children({ default: KeysHelp })}<KeysHelp {prefs} onclose={() => (help = false)} />{/snippet}
    </Lazy>
  {/if}
  {#if layouts?.dialog}
    <!-- Optional reads: the props are read once more as the box closes. -->
    <Lazy load={tabDialogChunk} what="the tab box" floating onclose={() => layouts && (layouts.dialog = null)}>
      {#snippet children({ default: TabDialog })}
        <TabDialog {layouts} kind={layouts?.dialog?.kind ?? 'new'} anchor={layouts?.dialog?.anchor ?? null} tabId={current.layout} onclose={() => layouts && (layouts.dialog = null)} />
      {/snippet}
    </Lazy>
  {/if}
</Tooltip.Provider>

<style>
  .shell {
    /* The small viewport: a phone's URL bar coming and going changes
       nothing on the page. */
    min-height: 100vh;
    min-height: 100svh;
    display: grid;
    grid-template-columns: var(--rail-w) minmax(0, 1fr);
    grid-template-rows: auto 1fr;
    grid-template-areas:
      'bar bar'
      'tabs content';
  }
  .shell > :global(.bar) {
    grid-area: bar;
  }
  .banners {
    position: sticky;
    top: var(--bar-real, var(--bar-h));
    z-index: 40;
    background: var(--bg);
  }
  .content {
    grid-area: content;
    padding: var(--s4);
    min-width: 0;
    width: 100%;
    max-width: 1680px;
  }

  /* The rail's surface and border run the page's full height (the rail
     itself is sticky and as tall as the window). */
  @media (min-width: 900px) {
    .shell:not([data-tabs='top']) {
      background: linear-gradient(
        to right,
        var(--surface) calc(var(--rail-w) - 1px),
        var(--border) calc(var(--rail-w) - 1px),
        var(--border) var(--rail-w),
        transparent var(--rail-w)
      );
    }
  }

  /* Tabs along the top. */
  .shell[data-tabs='top'] {
    grid-template-columns: minmax(0, 1fr);
    grid-template-rows: auto auto 1fr;
    grid-template-areas:
      'bar'
      'tabs'
      'content';
  }
  /* Below 900 px: a bottom tab bar, whatever the setting. */
  @media (max-width: 899px) {
    .shell,
    .shell[data-tabs='top'] {
      grid-template-columns: minmax(0, 1fr);
      grid-template-rows: auto 1fr;
      grid-template-areas:
        'bar'
        'content';
    }
    .content {
      padding: var(--s3) max(var(--s3), env(safe-area-inset-right)) calc(76px + env(safe-area-inset-bottom)) max(var(--s3), env(safe-area-inset-left));
    }
  }
</style>
