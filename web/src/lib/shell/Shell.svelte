<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The frame around every tab: the top bar, the tabs (on the left or
  // along the top; a bottom bar below 900 px) and the banner over the
  // active tab's content.
  import type { Snippet } from 'svelte';
  import * as Tooltip from '$lib/ui/tooltip';
  import TopBar from './TopBar.svelte';
  import Banner from './Banner.svelte';
  import type { App } from './app.svelte';
  import type { Prefs } from './prefs.svelte';
  import type { Theme } from '../theme.svelte';
  import type { Auth } from '../auth.svelte';
  import type { Route } from '../../routes';

  let {
    app,
    theme,
    prefs,
    auth,
    routes,
    current,
    children,
  }: { app: App; theme: Theme; prefs: Prefs; auth: Auth; routes: Route[]; current: Route; children: Snippet } = $props();
</script>

<Tooltip.Provider delayDuration={300}>
  <div class="shell" data-tabs={prefs.tabs} data-testid="shell">
    <TopBar {app} {theme} {prefs} {auth} />
    <nav class="tabs" aria-label="Tabs" data-testid="tabs">
      {#each routes as r (r.path)}
        <a href={`#${r.path}`} aria-current={r === current ? 'page' : undefined} data-testid="tab">
          <r.icon class="ticon" aria-hidden="true" />
          <span>{r.label}</span>
        </a>
      {/each}
    </nav>
    <div class="content">
      <Banner {app} />
      {@render children()}
    </div>
  </div>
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
  }
  .tabs a {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 3px;
    padding: 9px 2px;
    border-radius: var(--r);
    color: var(--text-2);
    font-size: 10.5px;
    font-weight: 500;
    text-decoration: none;
    text-align: center;
  }
  .tabs a:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .tabs a[aria-current='page'] {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
  .tabs :global(.ticon) {
    width: 20px;
    height: 20px;
    stroke-width: 1.8;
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
  .shell[data-tabs='top'] .tabs {
    flex-direction: row;
    gap: 2px;
    padding: 0 10px;
    height: auto;
    position: static;
    border-right: 0;
    border-bottom: 1px solid var(--border);
    overflow-x: auto;
  }
  .shell[data-tabs='top'] .tabs a {
    flex-direction: row;
    gap: 7px;
    padding: 11px 14px 10px;
    border-radius: 0;
    font-size: 13px;
    border-bottom: 2px solid transparent;
    white-space: nowrap;
  }
  .shell[data-tabs='top'] .tabs a:hover {
    background: transparent;
  }
  .shell[data-tabs='top'] .tabs a[aria-current='page'] {
    background: transparent;
    color: var(--accent-text);
    border-bottom-color: var(--accent);
    font-weight: 600;
  }
  .shell[data-tabs='top'] :global(.ticon) {
    width: 17px;
    height: 17px;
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
    .shell .tabs,
    .shell[data-tabs='top'] .tabs {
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
      padding: 4px 4px calc(4px + env(safe-area-inset-bottom));
      border-right: 0;
      border-bottom: 0;
      border-top: 1px solid var(--border);
      background: var(--surface);
    }
    .shell .tabs a,
    .shell[data-tabs='top'] .tabs a {
      flex: 1;
      flex-direction: column;
      gap: 2px;
      padding: 6px 2px;
      border-radius: var(--r);
      border-bottom: 0;
      font-size: 11px;
    }
    .shell .tabs a[aria-current='page'],
    .shell[data-tabs='top'] .tabs a[aria-current='page'] {
      background: var(--accent-soft);
      color: var(--accent-text);
    }
    .content {
      padding: var(--s3) var(--s3) calc(72px + env(safe-area-inset-bottom));
    }
  }
</style>
