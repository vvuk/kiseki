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
  import TabDialog from '../panels/TabDialog.svelte';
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
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="shell" data-tabs={prefs.tabs} data-testid="shell" style:--bar-real={barH ? `${barH}px` : null}>
    <TopBar {app} {theme} {prefs} {auth} {layouts} layoutTab={auth.needed ? null : (current.layout ?? null)} />
    <TabStrip {routes} {current} {layouts} />
    <div class="content">
      <div class="banners" data-testid="banners"><Banner {app} /></div>
      <Banner {app} part="flow" />
      {@render children()}
    </div>
  </div>
  {#if layouts?.dialog}
    <TabDialog {layouts} kind={layouts.dialog.kind} anchor={layouts.dialog.anchor} tabId={current.layout} onclose={() => layouts && (layouts.dialog = null)} />
  {/if}
</Tooltip.Provider>

<style>
  .shell {
    min-height: 100vh;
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
      padding: var(--s3) var(--s3) calc(72px + env(safe-area-inset-bottom));
    }
  }
</style>
