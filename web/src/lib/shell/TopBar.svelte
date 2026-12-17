<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The top bar on every tab: brand, printer, the daemon's state, every
  // heater, the devices, settings, log out and the emergency stop. The
  // state pill opens the Machine panel's basic view in a popover, a heater
  // chip the Temperatures panel's (the same components as on a tab), the
  // menu's "All settings…" the settings; all three are non-modal boxes
  // under the bar and the banners (`Popout`).
  import { SETTINGS_EVENT } from './shortcuts';
  import OctagonXIcon from '@lucide/svelte/icons/octagon-x';
  import LogOutIcon from '@lucide/svelte/icons/log-out';
  import PencilIcon from '@lucide/svelte/icons/pencil';
  import * as Tooltip from '$lib/ui/tooltip';
  import SettingsMenu from './SettingsMenu.svelte';
  import WrenchIcon from '@lucide/svelte/icons/wrench';
  import Lazy from './Lazy.svelte';
  import { settingsChunk } from './chunk';
  import Popout from './Popout.svelte';
  import PanelHost from '../panels/PanelHost.svelte';
  import { type Snippet, untrack } from 'svelte';
  import { devices, heaterChips, noPrinter, pill, stopOff, type Tone } from './status';
  import { feedStatusFor } from '../monitor/feed-status.svelte';
  import { stopPress } from './stop-press';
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
  // printer state at all, and the stop says why it cannot send. A
  // recording (the monitor feed said so itself): no printer, said plainly.

  // The feed status is made here, never inside a derived (a state made inside a
  // derived is not tracked by it).
  const feed = feedStatusFor(untrack(() => app));
  const none = $derived(feed.recording ? noPrinter(feed.status) : null);
  const st = $derived(
    none
      ? none.pill
      : auth.needed
        ? { label: 'Not logged in', detail: null, tone: 'off' as Tone }
        : pill(app.link, app.objs, app.live, app.storeError, app.everOpen),
  );
  // Heaters and devices only while live: never the last connection's.
  const chips = $derived(app.live ? heaterChips(app.objs) : []);
  const devs = $derived(app.live ? devices(app.objs) : null);
  const loggedIn = $derived(auth.status?.required === true && auth.status.ok);
  // The stop is enabled unless the page positively knows that it cannot
  // reach a printer: the monitor feed said this server plays a recording
  // (and no printer API answered since), or a login is known to be needed
  // (the page closed its own link). Never because the API is missing or
  // failing: a click while the link is down sends nothing and says so
  // (`app.run` refuses at once and never re-sends).
  const stopDisabled = $derived(stopOff(feed.recording, auth.needed));
  const stopTitle = $derived(
    none
      ? none.stop
      : auth.needed
        ? 'Connect to use the emergency stop'
        : app.link === 'open'
          ? 'Heaters off, every device halted; the motors stay enabled'
          : 'Heaters off, every device halted; not connected to the daemon now: a click says it could not send',
  );
  const devText = $derived(devs ? (devs.up === devs.total ? `${devs.total} ${devs.total === 1 ? 'device' : 'devices'} up` : `${devs.up} of ${devs.total} devices up`) : '');

  const TONE: Record<Tone, string> = {
    ok: 'var(--state-idle)',
    busy: 'var(--state-busy)',
    warn: 'var(--state-warn)',
    fault: 'var(--state-fault)',
    off: 'var(--state-off)',
  };
  // The popovers: one open at a time.
  let pop = $state<{ kind: 'machine' } | { kind: 'heater'; name: string } | { kind: 'settings' } | null>(null);
  let pillEl = $state<HTMLElement | null>(null);
  let chipsEl = $state<HTMLElement | null>(null);
  let menuEl = $state<HTMLElement | null>(null);
  let popAside = $state.raw<Snippet | null>(null);
  const canPop = $derived(!auth.needed && !feed.recording);
  function toggle(p: NonNullable<typeof pop>) {
    popAside = null;
    pop = pop && pop.kind === p.kind && (p.kind !== 'heater' || (pop.kind === 'heater' && pop.name === p.name)) ? null : p;
  }
  const chipAnchor = (name: string) => chipsEl?.querySelector<HTMLElement>(`[data-heater="${CSS.escape(name)}"]`) ?? chipsEl;
  // The `,` shortcut (`shortcuts.ts`): the settings, opened (not toggled).
  $effect(() => {
    const open = () => {
      popAside = null;
      pop = { kind: 'settings' };
    };
    window.addEventListener(SETTINGS_EVENT, open);
    return () => window.removeEventListener(SETTINGS_EVENT, open);
  });
  $effect(() => {
    // Logged out: nothing of the printer stays open.
    if (auth.needed && pop && pop.kind !== 'settings') pop = null;
  });

  // Printing is tinted; idle is calm (the dot alone says "ok").
  const tinted = $derived(st.tone !== 'ok' || st.label === 'Printing');
</script>

<header class="bar" data-testid="top-bar">
  <a class="brand" href="#/monitor" aria-label="Kiseki">
    <svg viewBox="0 0 24 24" aria-hidden="true" class="logo"><path d="M3 18c4 0 5-12 9-12s5 12 9 12" /></svg>
    <span class="word">Kiseki</span>
  </a>
  <!-- The printer and its state: side by side on a wide window; below
       900 px one block, the name over the state (the phone design). -->
  <div class="who">
  {#if app.hello?.printer}
    <div class="printer">
      <span class="name" data-testid="printer-name" title={app.hello.printer}>{app.hello.printer}</span>
    </div>
  {/if}

  <button
    class="pill"
    class:tinted
    style:--tone={TONE[st.tone]}
    bind:this={pillEl}
    disabled={!canPop}
    aria-haspopup="dialog"
    aria-expanded={pop?.kind === 'machine'}
    title={canPop ? 'The machine: devices, homed axes, recover, reconnect' : ''}
    onclick={() => toggle({ kind: 'machine' })}
    data-testid="state-pill"
    data-tone={st.tone}
  >
    <span class="dot" aria-hidden="true"></span>
    <span class="pst" role="status" aria-live="polite">
      <span class="label" data-testid="state-label">{st.label}</span>
      {#if st.detail}<span class="detail" class:mono={/^\d/.test(st.detail)} data-testid="state-detail" title={st.detail}>{st.detail}</span>{/if}
    </span>
  </button>
  </div>

  <div class="chips" data-testid="heater-chips" bind:this={chipsEl}>
    {#each chips as c (c.name)}
      <button
        class="chip"
        data-testid="heater-chip"
        data-heater={c.name}
        aria-haspopup="dialog"
        aria-expanded={pop?.kind === 'heater' && pop.name === c.name}
        title={`${c.name}: ${c.now} °C, ${c.target ? `target ${c.target}C` : 'off'}; tap or click to set a target`}
        onclick={() => toggle({ kind: 'heater', name: c.name })}
      >
        <span class="swatch" style:background={c.color} aria-hidden="true"></span>
        <span class="hname">{c.name}</span>
        <span class="mono val"><span data-testid="heater-now">{c.now}</span>{#if c.target}<span class="target sep" data-testid="heater-target">/ {c.target}</span>{:else}<span class="target">°</span>{/if}</span>
      </button>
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
    <!-- The Setup page (config files and boards): its own entry, `setup/`. -->
    <a class="edit-btn" href="setup/" title="Setup: write the printer config and board files" data-testid="setup-link"><WrenchIcon class="size-4" aria-hidden="true" /><span class="etext">Setup</span></a>
    <SettingsMenu {theme} {prefs} bind:trigger={menuEl} onsettings={() => toggle({ kind: 'settings' })} />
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
  <!-- A touch or pen press acts on its own pointerup (a tap that stops
       a fling gets no click): `stop-press.ts`. -->
  <button class="estop" disabled={stopDisabled} use:stopPress={() => void app.estop()} title={stopTitle} data-testid="estop">
    <OctagonXIcon class="size-[18px]" aria-hidden="true" />
    <span class="long">Emergency stop</span><span class="short">Stop</span>
  </button>
</header>

<!-- The popover's header line: the panel's own, and "values not live"
     as the panel frame shows it (the popover has no frame). -->
{#snippet popHead()}
  {#if popAside}{@render popAside()}{/if}
  {#if !app.panelsLive}<span class="pstale" role="status" title={app.staleWhy ?? ''} data-testid="pop-stale">values not live</span>{/if}
{/snippet}
{#if pop?.kind === 'machine'}
  <Popout anchor={pillEl} label="Machine" title="Machine" onclose={() => (pop = null)} testid="machine-pop" width={440}>
    {#snippet aside()}{@render popHead()}{/snippet}
    <PanelHost {app} type="machine" options={{ popover: true }} onaside={(s) => (popAside = s)} />
  </Popout>
{:else if pop?.kind === 'heater'}
  <Popout anchor={chipAnchor(pop.name)} label="Temperatures" title="Temperatures" onclose={() => (pop = null)} testid="heater-pop" width={480}>
    {#snippet aside()}{@render popHead()}{/snippet}
    <PanelHost {app} type="temperatures" options={{ popover: true, focus: pop.name }} onaside={(s) => (popAside = s)} />
  </Popout>
{:else if pop?.kind === 'settings'}
  <Lazy load={settingsChunk} what="the settings" floating onclose={() => (pop = null)}>
    {#snippet children({ default: Settings })}
      <Settings {theme} {prefs} {layouts} {layoutTab} anchor={menuEl} onclose={() => (pop = null)} />
    {/snippet}
  </Lazy>
{/if}

<style>
  .bar {
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: var(--bar-h);
    /* Fixed insets, not the density's spacing: the stop (the last item)
       stays where it is in every density. */
    /* The notch and rounded corners (viewport-fit=cover): 0 on a desktop. */
    padding: max(8px, env(safe-area-inset-top)) max(16px, env(safe-area-inset-right)) 8px max(16px, env(safe-area-inset-left));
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
  .who {
    display: contents;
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
    font: inherit;
    color: inherit;
    cursor: pointer;
    text-align: left;
  }
  .pill:disabled {
    cursor: default;
  }
  .pill:hover:not(:disabled),
  .pill[aria-expanded='true'] {
    border-color: color-mix(in srgb, var(--tone, var(--accent)) 70%, var(--border));
  }
  .pst {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    min-width: 0;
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
  .chip {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    white-space: nowrap;
    flex: none;
    font: inherit;
    color: inherit;
    background: transparent;
    border: 1px solid transparent;
    border-radius: 8px;
    padding: 3px 6px;
    cursor: pointer;
  }
  .chip:hover,
  .chip[aria-expanded='true'] {
    border-color: var(--border);
    background: var(--surface-2);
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
  a.edit-btn {
    text-decoration: none;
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
    /* A press that starts on the stop is never a pan or a zoom: the
       browser does not take the pointer (pointercancel) for a finger
       that moves a little on it (stop-press.ts). */
    touch-action: none;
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
  /* A finger needs room: 44 px on a coarse pointer, in every density
     and accent (a fine pointer keeps the 38 px box). */
  @media (pointer: coarse) {
    .estop {
      height: 44px;
    }
    .icon-btn,
    .edit-btn {
      min-height: 44px;
      min-width: 44px;
    }
    .chip {
      min-height: 36px;
    }
  }
  /* A finger's room for the state pill and the heater chips below 900 px
     without a taller bar: their hit area reaches 44 px into what is
     around them that takes no press (the printer's name above the pill,
     the bar's bottom padding below the chips), never over the stop. */
  @media (pointer: coarse) and (max-width: 899px) {
    .devs {
      min-height: 36px;
    }
    /* The chips' row scrolls sideways, which clips: room inside it for
       the chips' hit area, taken back from the bar's bottom padding. */
    .chips {
      padding-bottom: 10px;
      margin-bottom: -10px;
    }
    .pill,
    .chip,
    .devs {
      position: relative;
    }
    .pill::after,
    .chip::after,
    .devs::after {
      content: '';
      position: absolute;
      left: 0;
      right: 0;
    }
    .pill::after {
      top: -13px;
      bottom: -6px;
    }
    .chip::after,
    .devs::after {
      top: 0;
      bottom: -10px;
    }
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
      padding: max(8px, env(safe-area-inset-top)) max(12px, env(safe-area-inset-right)) 8px max(12px, env(safe-area-inset-left));
    }
    .who {
      display: flex;
      flex-direction: column;
      align-items: flex-start;
      gap: 2px;
      flex: 1 1 0;
      min-width: 0;
    }
    .printer {
      padding-left: 2px;
      border-left: 0;
      max-width: 100%;
    }
    .pill {
      max-width: 100%;
      padding: 3px 10px 3px 8px;
    }
    /* The heaters and the devices share the second row. */
    .chips {
      order: 10;
      flex: 1 1 0;
      min-width: calc(100% - 9rem);
      overflow-x: auto;
      scrollbar-width: none;
      /* More chips past the edge: they fade out there. */
      mask-image: linear-gradient(to right, #000 calc(100% - 24px), transparent);
      gap: 6px;
    }
    .chip {
      border-color: var(--border);
      background: var(--surface-2);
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
  /* Forced colours (a high-contrast mode): the stop keeps its red and
     white, the one colour that must survive. */
  @media (forced-colors: active) {
    .estop:not(:disabled) {
      forced-color-adjust: none;
    }
  }
  /* The narrowest phones: Edit layout only in the settings, so the name
     and the state keep the room. */
  @media (max-width: 379px) {
    .edit-btn {
      display: none;
    }
  }
  .pstale {
    font-size: 11px;
    padding: 1px 7px;
    margin-left: 6px;
    border-radius: 999px;
    border: 1px solid color-mix(in srgb, var(--warn) 50%, var(--border));
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
    white-space: nowrap;
  }
</style>
