<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  import { onDestroy, onMount, untrack } from 'svelte';
  import { auth } from './lib/auth.svelte';
  import Login from './lib/Login.svelte';
  import { router } from './lib/router.svelte';
  import { theme } from './lib/theme.svelte';
  import { App, provideApp } from './lib/shell/app.svelte';
  import { LayoutStore, provideLayouts } from './lib/panels/store.svelte';
  import { known } from './lib/panels/registry';
  import { prefs } from './lib/shell/prefs.svelte';
  import Shell from './lib/shell/Shell.svelte';
  import { routes } from './routes';
  import { heatHistory } from './lib/panels/printing/heat-history.svelte';
  import type { Component } from 'svelte';

  const route = $derived(routes.find((r) => r.path === router.path || r.aliases?.includes(router.path)) ?? routes[0]);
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
  // The Temperatures chart's record: from the moment the page opened.
  heatHistory.start(app);
  onMount(() => void auth.check());
  onDestroy(() => {
    heatHistory.stop();
    app.stop();
  });
  $effect(() => {
    const needed = auth.needed;
    untrack(() => app.followAuth(needed));
  });
</script>

<Shell {app} {theme} {prefs} {auth} {layouts} {routes} current={route}>
  {#if auth.problem}
    <p class="auth-problem" role="status" data-testid="auth-problem">{auth.problem}</p>
  {/if}
  {#if auth.needed}
    <Login />
  {:else if route.lazy}
    {#await (route.component as () => Promise<{ default: Component }>)()}
      <p class="loading" role="status">Loading {route.label}…</p>
    {:then m}
      <m.default />
    {:catch e}
      <p class="auth-problem" role="alert">{route.label} did not load: {e instanceof Error ? e.message : String(e)}. Reload the page.</p>
    {/await}
  {:else}
    {@const Page = route.component as Component}
    <Page />
  {/if}
</Shell>

<style>
  .loading {
    color: var(--text-3);
    margin: 0;
  }
  .auth-problem {
    margin: 0 0 var(--s3);
    padding: var(--s2) var(--s3);
    border: 1px solid var(--fault);
    border-radius: 6px;
    color: var(--fault);
  }
</style>
