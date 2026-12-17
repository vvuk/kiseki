<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The Setup page: header (tabs, the "writes your config" notice, the
     daemon's state, the way back to the printer page), then the view of
     the route. The printer page's login and theme. -->
<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import SunMoonIcon from '@lucide/svelte/icons/sun-moon';
  import SunIcon from '@lucide/svelte/icons/sun';
  import MoonIcon from '@lucide/svelte/icons/moon';
  import LogOutIcon from '@lucide/svelte/icons/log-out';
  import { auth } from '../lib/auth.svelte';
  import Login from '../lib/Login.svelte';
  import { SCHEME_NAMES, theme } from '../lib/theme.svelte';
  import { Session } from './session.svelte';
  import { Nav } from './nav.svelte';
  import type { SetupApi } from './api';
  import { statePill } from './words';
  import AskDialog from './ui/AskDialog.svelte';
  import Home from './ui/Home.svelte';
  import Boards from './ui/Boards.svelte';
  import Editor from './ui/Editor.svelte';

  let { api = null }: { api?: SetupApi | null } = $props();

  // svelte-ignore state_referenced_locally
  const session = new Session(api, { onClosed: () => auth.lost() });
  const nav = new Nav();
  const route = $derived(nav.route);
  const pill = $derived(statePill(session));
  const loggedIn = $derived(auth.status?.required === true && auth.status.ok);
  const SchemeIcon = $derived(theme.choice === 'system' ? SunMoonIcon : theme.scheme === 'dark' ? MoonIcon : SunIcon);
  const tab = $derived(route.page === 'file' ? (route.id.startsWith('board:') ? 'boards' : 'printer') : route.page);

  let started = false;
  onMount(() => {
    if (session.mock) {
      session.start();
      return;
    }
    void auth.check();
    return auth.listen();
  });
  // The socket runs unless a login is known to be needed.
  $effect(() => {
    if (session.mock) return;
    if (auth.needed) {
      if (started) session.stop();
      started = false;
    } else if (!started) {
      started = true;
      session.start();
    }
  });
  onDestroy(() => session.stop());
</script>

<div class="setup">
  <header class="top" data-testid="setup-top">
    <a class="brand" href="#/">Kiseki<small>Setup</small></a>
    <nav class="tabs" aria-label="Setup">
      <a class="tab" href="#/" aria-current={tab === 'home' ? 'page' : undefined}>Home</a>
      <a class="tab" href="#/file/printer" aria-current={tab === 'printer' ? 'page' : undefined}>Printer config</a>
      <a class="tab" href="#/boards" aria-current={tab === 'boards' ? 'page' : undefined}>Boards</a>
      <a class="tab" href="#/firmware" aria-current={tab === 'firmware' ? 'page' : undefined}>Firmware</a>
    </nav>
    <span class="sp"></span>
    <span class="writes" data-testid="writes-notice">This page writes your config files</span>
    {#if session.state?.default_password}
      <a class="pwd" href="#/" data-testid="password-notice" title="The daemon's port opens with the default password: anyone on the network can change this printer's config. Set a password (see Home)."
        >Default password in force</a
      >
    {/if}
    <span class="pill" role="status" data-testid="state-pill" title={pill.title}><span class="dot {pill.tone}"></span>{pill.text}</span>
    <button class="icon" onclick={() => theme.cycle()} title={`Colour scheme: ${theme.choice === 'system' ? 'auto' : SCHEME_NAMES[theme.scheme]} (click to change)`} aria-label="Change the colour scheme">
      <SchemeIcon class="size-4" aria-hidden="true" />
    </button>
    {#if loggedIn}
      <button class="icon" onclick={() => void auth.logout()} title="Log out: forget the token in this browser" aria-label="Log out"><LogOutIcon class="size-4" aria-hidden="true" /></button>
    {/if}
    <a class="btn sm" href="../" data-testid="printer-link">Printer page →</a>
  </header>

  <main>
    {#if session.mock}
      <p class="mock-note" role="note">Mock daemon: nothing here reaches a printer (a dev build with <span class="mono">?mock</span>).</p>
    {/if}
    {#if auth.problem}<p class="banner fault" role="status">{auth.problem}</p>{/if}
    {#if session.problem}<p class="banner fault" role="alert">{session.problem}</p>{/if}
    {#if session.lastError && !auth.needed}
      <p class="banner warn" role="status" data-testid="not-up">The printer is not up: {session.lastError}</p>
    {/if}
    {#if auth.needed}
      <Login />
    {:else if route.page === 'home'}
      <Home {session} {nav} />
    {:else if route.page === 'boards'}
      <Boards {session} {nav} />
    {:else if route.page === 'file'}
      {#key `${route.id}#${session.epoch}`}
        <Editor {session} {nav} id={route.id} />
      {/key}
    {:else if route.page === 'firmware'}
      <section class="card notbuilt" data-testid="firmware">
        <h2>Firmware and flashing</h2>
        <p class="muted">
          Not built yet. This tab will show, per device, the firmware the config needs and the one it runs, and flash from the daemon after a
          confirmation.
        </p>
        <p class="muted">
          Until then, build and flash with <span class="mono">ks-fw</span> (<span class="mono">ks-fw build --config printer.kdl --device main</span>, then
          <span class="mono">ks-fw flash</span>), as the user guide's chapter "Flashing" says.
        </p>
      </section>
    {:else}
      <p class="card">No page <span class="mono">{route.path}</span> here. <a href="#/">Home</a></p>
    {/if}
  </main>
  <AskDialog />
</div>

<style>
  .top {
    position: sticky;
    top: 0;
    z-index: 5;
    min-height: var(--bar-h);
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px 14px;
    padding: 8px var(--s4);
    background: var(--surface);
    border-bottom: 1px solid var(--border);
  }
  .brand {
    font-weight: 650;
    font-size: var(--f-lg);
    color: var(--text);
    text-decoration: none;
  }
  .brand small {
    font-weight: 500;
    color: var(--text-3);
    margin-left: 6px;
    font-size: var(--f-md);
  }
  .tabs {
    display: flex;
    gap: 4px;
    flex-wrap: wrap;
  }
  .tab {
    padding: 6px 12px;
    border-radius: var(--radius-control);
    color: var(--text-2);
    text-decoration: none;
  }
  .tab:hover {
    color: var(--text);
    background: var(--surface-2);
  }
  .tab[aria-current='page'] {
    background: var(--accent-soft);
    color: var(--accent-text);
    font-weight: 600;
  }
  .sp {
    flex: 1;
  }
  .writes {
    font-size: var(--f-sm);
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
  .pwd {
    font-size: var(--f-sm);
    font-weight: 600;
    padding: 3px 10px;
    border-radius: var(--radius-pill);
    border: 1px solid color-mix(in srgb, var(--fault) 50%, var(--border));
    background: color-mix(in srgb, var(--fault) 12%, var(--surface));
    color: color-mix(in srgb, var(--fault) var(--tone-ink), var(--text));
    text-decoration: none;
    white-space: nowrap;
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    padding: 3px 10px;
    border-radius: var(--radius-pill);
    font-size: var(--f-sm);
    border: 1px solid var(--border);
    background: var(--surface-2);
    color: var(--text-2);
    white-space: nowrap;
  }
  .icon {
    display: inline-grid;
    place-items: center;
    width: var(--control-h);
    height: var(--control-h);
    border: 1px solid var(--border);
    border-radius: var(--radius-control);
    background: var(--surface);
    color: var(--text-2);
    cursor: pointer;
  }
  main {
    padding: var(--s4);
    max-width: 1600px;
    margin: 0 auto;
  }
  .mock-note {
    margin: 0 0 var(--s3);
    font-size: var(--f-sm);
    color: var(--text-3);
    border: 1px dashed var(--border);
    border-radius: var(--r);
    padding: 4px 10px;
  }
  .notbuilt p {
    max-width: 70ch;
  }
  @media (max-width: 700px) {
    .top {
      padding: 8px var(--s3);
    }
    .writes {
      order: 10;
      flex-basis: 100%;
    }
    main {
      padding: var(--s3) var(--s2);
    }
  }
</style>
