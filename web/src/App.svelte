<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  import { onMount } from 'svelte';
  import { auth } from './lib/auth.svelte';
  import Login from './lib/Login.svelte';
  import { router } from './lib/router.svelte';
  import { theme } from './lib/theme.svelte';
  import { routes } from './routes';

  const route = $derived(routes.find((r) => r.path === router.path) ?? routes[0]);
  const schemeLabel = $derived(theme.forced === null ? `auto (${theme.system})` : theme.forced);
  // A daemon on the network needs a token: the login form replaces the
  // page until the browser holds the cookie.
  onMount(() => void auth.check());
</script>

<div class="shell">
  <nav class="bar" aria-label="Sections">
    <a class="brand" href="#/monitor">Kiseki</a>
    <ul>
      {#each routes as r (r.path)}
        <li>
          <a href={`#${r.path}`} aria-current={r === route ? 'page' : undefined}>{r.label}</a>
        </li>
      {/each}
    </ul>
    {#if auth.status?.required && auth.status.ok}
      <button class="scheme" onclick={() => void auth.logout()} title={`Logged in as ${auth.status.name ?? '?'}: forget the token in this browser`}>
        Log out
      </button>
    {/if}
    <button class="scheme" onclick={() => theme.cycle()} title="Colour scheme: system, light, dark">
      <span class="wide-only">Theme: </span>{schemeLabel}
    </button>
  </nav>
  <main>
    {#if auth.problem}
      <p class="auth-problem" role="status" data-testid="auth-problem">{auth.problem}</p>
    {/if}
    {#if auth.needed}
      <Login />
    {:else}
      <route.component />
    {/if}
  </main>
</div>

<style>
  .shell {
    min-height: 100vh;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s4);
    padding: 0 var(--s4);
    height: 44px;
    border-bottom: 1px solid var(--border);
    background: var(--surface);
    position: sticky;
    top: 0;
    z-index: 10;
  }
  .brand {
    font-weight: 650;
    letter-spacing: 0.02em;
    color: var(--text);
    text-decoration: none;
  }
  ul {
    display: flex;
    gap: var(--s1);
    list-style: none;
    margin: 0;
    padding: 0;
    flex: 1;
  }
  ul a {
    display: block;
    padding: var(--s1) var(--s3);
    border-radius: 6px;
    color: var(--text-2);
    text-decoration: none;
    font-size: var(--f-md);
  }
  ul a[aria-current='page'] {
    color: var(--text);
    background: var(--surface-2);
  }
  .scheme {
    border: 1px solid var(--border);
    background: transparent;
    border-radius: 6px;
    padding: 2px var(--s2);
    font-size: var(--f-sm);
    color: var(--text-2);
    cursor: pointer;
    white-space: nowrap;
  }
  main {
    padding: var(--s4);
    max-width: 1680px;
    margin: 0 auto;
  }
  .auth-problem {
    margin: 0 0 var(--s3);
    padding: var(--s2) var(--s3);
    border: 1px solid var(--fault);
    border-radius: 6px;
    color: var(--fault);
  }
  @media (max-width: 560px) {
    main {
      padding: var(--s3);
    }
    /* Three sections and the theme button on a phone. */
    .wide-only {
      display: none;
    }
    .bar {
      gap: var(--s2);
      padding: 0 var(--s3);
    }
    ul a {
      padding: var(--s1) var(--s2);
    }
  }
</style>
