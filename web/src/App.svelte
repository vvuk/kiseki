<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import { auth } from './lib/auth.svelte';
  import Login from './lib/Login.svelte';
  import { current as hashPath, router } from './lib/router.svelte';
  import { theme } from './lib/theme.svelte';
  import { App, provideApp } from './lib/shell/app.svelte';
  import { LayoutStore, provideLayouts } from './lib/panels/store.svelte';
  import { known } from './lib/panels/registry';
  import { prefs } from './lib/shell/prefs.svelte';
  import Shell from './lib/shell/Shell.svelte';
  import { missingTab, routeFor, tabRoutes } from './routes';
  import { defaultLayout } from './lib/panels/layout';
  import { heatHistory } from './lib/panels/printing/heat-history.svelte';
  import TabPage from './routes/TabPage.svelte';
  import { feedStatusFor, probeFeed } from './lib/monitor/feed-status.svelte';
  import { followServer } from './lib/shell/follow.svelte';

  // The app's one connection: open unless a login is known to be
  // needed (the emergency stop must not wait for
  // `/api/auth`, which may be failing while the socket works). A daemon
  // on the network needs a token: the login form replaces the page and
  // the connection is closed (`closed`: no printer state shown) until the
  // browser holds the cookie.
  // Every tab and panel uses it (`useApp`); the layout document of this
  // browser (`useLayouts`) holds the arranged tabs.
  const app = new App();
  provideApp(app);
  const layouts = new LayoutStore(known);
  provideLayouts(layouts);
  // The tabs are the layout document's (a document without tabs shows
  // the shipped ones).
  const routes = $derived(tabRoutes(layouts.shown.tabs.length ? layouts.shown : defaultLayout()));
  const route = $derived(routeFor(routes, router.path));
  const missing = $derived(missingTab(routes, router.path));
  // A tab that went in the edit session (deleted, an undo of its adding,
  // Cancel): the first tab shown instead, without a "no tab" line.
  let hadTab = $state<string | null>(null);
  $effect(() => {
    const m = missing;
    if (m === null) hadTab = route.layout;
    // Unless the page is already on its way elsewhere (a delete sets the
    // neighbour's address before the hashchange reaches the router).
    else if (hadTab === m && hashPath() === router.path) location.replace(`#/${route.layout}`);
  });
  // The Temperatures chart's record: from the moment the page opened.
  heatHistory.start(app);
  // Asked at once, and again when another tab logs in or out or the page
  // comes back into view while a login is needed.
  onMount(() => {
    void auth.check();
    return auth.listen();
  });
  onDestroy(() => {
    heatHistory.stop();
    app.stop();
  });
  // Whether this page plays a recording: only the monitor feed's own
  // statement says so (`FeedStatus.recording`), never a failing API; on a
  // `404` the feed is asked once more (`probeFeed`: one socket, closed
  // after its first record).
  const feed = feedStatusFor(app);
  followServer(app, auth, feed, () => probeFeed(feed));
</script>

<Shell {app} {theme} {prefs} {auth} {layouts} {routes} current={route}>
  {#if auth.problem && !feed.recording}
    <p class="auth-problem" role="status" data-testid="auth-problem">{auth.problem}</p>
  {/if}
  {#if missing !== null}
    <p class="no-tab" role="status" data-testid="no-tab">No tab “{missing}” in this layout: showing {route.label}.</p>
  {/if}
  {#if auth.needed}
    <Login />
  {:else}
    {#key route.layout}<TabPage tabId={route.layout} />{/key}
  {/if}
</Shell>

<style>
  .no-tab {
    margin: 0 0 var(--s3);
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .auth-problem {
    margin: 0 0 var(--s3);
    padding: var(--s2) var(--s3);
    border: 1px solid var(--fault);
    border-radius: 6px;
    color: var(--fault);
  }
</style>
