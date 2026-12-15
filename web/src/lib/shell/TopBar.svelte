<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The top bar on every tab: brand, printer, the daemon's state, every
  // heater, the devices, settings, log out and the emergency stop.
  import OctagonXIcon from '@lucide/svelte/icons/octagon-x';
  import LogOutIcon from '@lucide/svelte/icons/log-out';
  import PencilIcon from '@lucide/svelte/icons/pencil';
  import * as Tooltip from '$lib/ui/tooltip';
  import SettingsMenu from './SettingsMenu.svelte';
  import { devices, heaterChips, pill, type Tone } from './status';
  import type { App } from './app.svelte';
  import type { Theme } from '../theme.svelte';
  import type { Prefs } from './prefs.svelte';
  import type { Auth } from '../auth.svelte';
  import type { LayoutStore } from '../panels/store.svelte';

  let {
    app,
    theme,
    prefs,
    auth,
    layouts = null,
    layoutTab = null,
  }: { app: App; theme: Theme; prefs: Prefs; auth: Auth; layouts?: LayoutStore | null; layoutTab?: string | null } = $props();

  // Logged out (the login form shows; the app's link is closed): no
  // printer state at all, and the stop says why it cannot send.
  const st = $derived(
    auth.needed ? { label: 'Not logged in', detail: null, tone: 'off' as Tone } : pill(app.link, app.objs, app.live, app.storeError, app.everOpen),
  );
  // Heaters and devices only while live: never the last connection's.
  const chips = $derived(app.live ? heaterChips(app.objs) : []);
  const devs = $derived(app.live ? devices(app.objs) : null);
  const loggedIn = $derived(auth.status?.required === true && auth.status.ok);
  // The stop is enabled whenever the link is open, live or not: it can
  // send then (one `estop` per click).
  const stopReady = $derived(app.link === 'open');
  const stopTitle = $derived(
    stopReady
      ? 'Heaters off, every device halted; the motors stay enabled'
      : auth.needed
        ? 'Log in to use the emergency stop'
        : 'Not connected to the daemon: the stop cannot send',
  );
  const devText = $derived(devs ? (devs.up === devs.total ? `${devs.total} ${devs.total === 1 ? 'device' : 'devices'} up` : `${devs.up} of ${devs.total} devices up`) : '');

  const TONE: Record<Tone, string> = {
    ok: 'var(--state-idle)',
    busy: 'var(--state-busy)',
    warn: 'var(--state-warn)',
    fault: 'var(--state-fault)',
    off: 'var(--state-off)',
  };
  // Printing is tinted; idle is calm (the dot alone says "ok").
  const tinted = $derived(st.tone !== 'ok' || st.label === 'Printing');
</script>

<header class="bar" data-testid="top-bar">
  <a class="brand" href="#/monitor" aria-label="Kiseki">
    <svg viewBox="0 0 24 24" aria-hidden="true" class="logo"><path d="M3 18c4 0 5-12 9-12s5 12 9 12" /></svg>
    <span class="word">Kiseki</span>
  </a>
  {#if app.hello?.printer}
    <div class="printer">
      <span class="name" data-testid="printer-name" title={app.hello.printer}>{app.hello.printer}</span>
    </div>
  {/if}

  <div class="pill" class:tinted style:--tone={TONE[st.tone]} role="status" aria-live="polite" data-testid="state-pill" data-tone={st.tone}>
    <span class="dot" aria-hidden="true"></span>
    <span class="label" data-testid="state-label">{st.label}</span>
    {#if st.detail}<span class="detail" class:mono={/^\d/.test(st.detail)} data-testid="state-detail" title={st.detail}>{st.detail}</span>{/if}
  </div>

  <div class="chips" data-testid="heater-chips">
    {#if app.hello?.printer}
      <!-- Below 900 px the printer's name leads the second row. -->
      <span class="pname" data-testid="printer-name-narrow" title={app.hello.printer}>{app.hello.printer}</span>
    {/if}
    {#each chips as c (c.name)}
      <span class="chip" data-testid="heater-chip" data-heater={c.name} title={`${c.name}: ${c.now} °C, ${c.target ? `target ${c.target}C` : 'off'}`}>
        <span class="swatch" style:background={c.color} aria-hidden="true"></span>
        <span class="hname">{c.name}</span>
        <span class="mono val"><span data-testid="heater-now">{c.now}</span>{#if c.target}<span class="target sep" data-testid="heater-target">/ {c.target}</span>{:else}<span class="target">°</span>{/if}</span>
      </span>
    {/each}
  </div>

  {#if devs}
    <Tooltip.Root>
      <Tooltip.Trigger>
        {#snippet child({ props })}
          <button {...props} type="button" class="devs" class:down={devs.up < devs.total} aria-label={devText} data-testid="devices">
            <span class="ddot" aria-hidden="true"></span>
            <span class="dtext">{devText}</span>
          </button>
        {/snippet}
      </Tooltip.Trigger>
      <Tooltip.Content side="bottom">
        {devs.down.length ? `Link failed: ${devs.down.join('; ')}` : 'Every device has a working link'}
      </Tooltip.Content>
    </Tooltip.Root>
  {/if}

  <div class="tools">
    {#if layouts && layoutTab && !layouts.editing}
      <button class="edit-btn" onclick={() => layouts.edit(layoutTab)} title="Arrange this tab's panels: move, resize, add, remove" data-testid="edit-layout">
        <PencilIcon class="size-4" aria-hidden="true" /><span class="etext">Edit layout</span>
      </button>
    {/if}
    <SettingsMenu {theme} {prefs} />
    {#if loggedIn}
      <button
        class="icon-btn"
        onclick={() => void auth.logout()}
        title={`Logged in as ${auth.status?.name ?? '?'}: forget the token in this browser`}
        aria-label="Log out"
        data-testid="logout"
      >
        <LogOutIcon class="size-4" aria-hidden="true" />
      </button>
    {/if}
  </div>

  <!-- The emergency stop takes the first click whatever is open. Rule
       for every overlay (menu, tooltip, popover, dialog, sheet) of this
       app: it never blocks pointer events on the page (no modal menus:
       `src/lib/ui/*-content.svelte` default `preventScroll` to false) and
       never covers the top bar; the stop also keeps `pointer-events:
       auto` against a <body> set to none. Checked in a browser by
       `scripts/estop-check.mjs` (web/README.md). -->
  <button class="estop" disabled={!stopReady} onclick={() => void app.estop()} title={stopTitle} data-testid="estop">
    <OctagonXIcon class="size-[18px]" aria-hidden="true" />
    <span class="long">Emergency stop</span><span class="short">Stop</span>
  </button>
</header>

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: var(--bar-h);
    padding: 8px var(--s4);
    background: var(--surface);
    border-bottom: 1px solid var(--border);
    position: sticky;
    top: 0;
    /* Above everything on the page, a panel being dragged included
       (gridstack lifts it to 10000): the stop is never covered. */
    z-index: 10001;
  }
  .brand {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    color: var(--text);
    text-decoration: none;
    font-weight: 700;
    letter-spacing: 0.01em;
    flex: none;
  }
  .logo {
    width: 22px;
    height: 22px;
    fill: none;
    stroke: var(--accent);
    stroke-width: 2.2;
    stroke-linecap: round;
  }
  .printer {
    display: flex;
    flex-direction: column;
    line-height: 1.2;
    padding-left: var(--s3);
    border-left: 1px solid var(--border);
    min-width: 0;
    flex: none;
    max-width: 18ch;
  }
  .printer .name {
    font-weight: 600;
    font-size: 13px;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .pill {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    padding: 5px 12px 5px 10px;
    border-radius: var(--radius-pill);
    background: var(--surface-2);
    border: 1px solid var(--border);
    min-width: 0;
    max-width: 34ch;
    flex: 0 1 auto;
  }
  .pill.tinted {
    background: color-mix(in srgb, var(--tone) var(--tint), var(--surface));
    border-color: color-mix(in srgb, var(--tone) var(--tint-border), var(--surface));
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--tone);
    flex: none;
  }
  .label {
    font-weight: 600;
    font-size: 13px;
    white-space: nowrap;
  }
  .pill.tinted .label {
    color: color-mix(in srgb, var(--tone) 70%, var(--text));
  }
  .detail {
    font-size: 12px;
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .mono {
    font-family: var(--mono);
    font-variant-numeric: tabular-nums;
  }
  .chips {
    display: flex;
    align-items: center;
    gap: 14px;
    flex: 1 1 0;
    min-width: 0;
    overflow: hidden;
  }
  .pname {
    display: none;
    flex: none;
    max-width: 16ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: 600;
    font-size: 12px;
    padding-right: 12px;
    border-right: 1px solid var(--border);
  }
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    white-space: nowrap;
    flex: none;
  }
  .swatch {
    width: 8px;
    height: 8px;
    border-radius: 2px;
  }
  .hname {
    font-size: 12px;
    color: var(--text-2);
    text-transform: capitalize;
  }
  .val {
    font-size: 13px;
  }
  .target {
    color: var(--text-3);
  }
  .sep {
    margin-left: 0.3em;
  }
  .devs {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    font-size: 12px;
    color: var(--text-2);
    white-space: nowrap;
    flex: none;
    cursor: default;
    border: 0;
    background: transparent;
    padding: 4px 2px;
  }
  .ddot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--ok);
  }
  .devs.down {
    color: var(--warn);
  }
  .devs.down .ddot {
    background: var(--warn);
  }
  .tools {
    display: flex;
    align-items: center;
    gap: var(--s1);
    flex: none;
  }
  .edit-btn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: var(--control-h);
    padding: 0 10px;
    border-radius: var(--radius-control);
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text-2);
    font: inherit;
    font-size: 13px;
    font-weight: 500;
    cursor: pointer;
    white-space: nowrap;
  }
  .edit-btn:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .icon-btn {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: var(--control-h);
    height: var(--control-h);
    border-radius: var(--radius-control);
    border: 1px solid var(--border);
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
  }
  .icon-btn:hover {
    background: var(--surface-2);
    color: var(--text);
  }
  .estop {
    /* Clickable even while an overlay sets <body> to pointer-events: none. */
    pointer-events: auto;
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 38px;
    padding: 0 16px;
    border-radius: var(--radius-control);
    border: 1px solid var(--estop);
    background: var(--estop);
    color: #fff;
    font-weight: 700;
    letter-spacing: 0.03em;
    text-transform: uppercase;
    font-size: 13px;
    cursor: pointer;
    flex: none;
    white-space: nowrap;
  }
  .estop:hover:not(:disabled) {
    background: var(--estop-hover);
    border-color: var(--estop-hover);
  }
  .estop:disabled {
    opacity: 0.45;
    cursor: not-allowed;
  }
  .short {
    display: none;
  }
  @media (max-width: 1279px) {
    .etext {
      display: none;
    }
    .devs .dtext {
      display: none;
    }
  }
  /* Below 900 px: brand, state, settings and the stop on the first row;
     the heaters on a row of their own. */
  @media (max-width: 899px) {
    .bar {
      flex-wrap: wrap;
      gap: var(--s2) var(--s3);
      padding: 8px var(--s3);
    }
    .printer {
      display: none;
    }
    .pname {
      display: inline;
    }
    .pill {
      flex: 1 1 0;
      max-width: none;
    }
    /* The heaters and the devices share the second row. */
    .chips {
      order: 10;
      flex: 1 1 0;
      min-width: calc(100% - 9rem);
      overflow-x: auto;
      scrollbar-width: none;
    }
    .devs {
      order: 11;
    }
    .devs .dtext {
      display: inline;
    }
  }
  @media (max-width: 559px) {
    .word {
      display: none;
    }
    .devs .dtext {
      display: none;
    }
    .chips {
      min-width: calc(100% - 2rem);
    }
    .long {
      display: none;
    }
    .short {
      display: inline;
    }
    .estop {
      padding: 0 12px;
    }
  }
</style>
