<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Under the top bar on every tab: why the page cannot use the daemon, a
  // lost connection (or one never made), a fault with its reason, the
  // config's errors, the daemon's last error, and the refusal of a request
  // (any tab's or panel's): refused, or its answer lost with the
  // connection (it may have reached the daemon), or not sent; one line per
  // method, each kept until dismissed or until that method is sent again.
  import TriangleAlertIcon from '@lucide/svelte/icons/triangle-exclamation-point';
  import WifiOffIcon from '@lucide/svelte/icons/wifi-off';
  import OctagonAlertIcon from '@lucide/svelte/icons/octagon-exclamation-point';
  import XIcon from '@lucide/svelte/icons/x';
  import ChevronDownIcon from '@lucide/svelte/icons/chevron-down';
  import { clock } from '../monitor/format';
  import type { ConfigObj, DaemonObj, MachineObj } from '../api/types';
  import { machineReasons, stateWhy } from '../control/controls';
  import type { App } from './app.svelte';
  import { onMount, untrack } from 'svelte';
  import { feedStatusFor } from '../monitor/feed-status.svelte';
  import { noPrinter } from './status';

  /** `sticky`: the banners that stay under the top bar (faults, the link,
   *  failures); `flow`: the recording's info line, which scrolls away with
   *  the page (on a phone it took an eighth of the screen). */
  let { app, part = 'sticky' }: { app: App; part?: 'sticky' | 'flow' } = $props();
  // A recording (the feed said so): one plain line, no link banner.

  // The feed status is made here, never inside a derived (a state made inside a
  // derived is not tracked by it).
  const feed = feedStatusFor(untrack(() => app));
  const none = $derived(feed.recording ? noPrinter(feed.status) : null);

  const machine = $derived(app.objs.get<MachineObj>('machine'));
  const faulted = $derived(app.summary === 'faulted');
  // The config's errors and the daemon's last error: only while live.
  const config = $derived(app.live ? app.objs.get<ConfigObj>('config') : null);
  // Recover: the Machine panel's request and rule.
  const daemon = $derived(app.objs.get<DaemonObj>('daemon'));
  const recoverWhy = $derived(machineReasons(stateWhy(app), app.summary, daemon?.queue_running, daemon?.queue_pending).recover);
  const lastError = $derived(app.live ? (app.objs.get<DaemonObj>('daemon')?.last_error ?? null) : null);

  // A small screen (a phone, or any window under 500 px tall): the fault
  // banner is compact, its words cut to two lines; a tap on them shows
  // the rest (at most a quarter of the window, scrolled inside). Recover
  // stays beside them.
  const SMALL = '(max-width: 899px), (max-height: 500px)';
  let small = $state(typeof matchMedia === 'function' && matchMedia(SMALL).matches);
  let faultOpen = $state(false);
  onMount(() => {
    if (typeof matchMedia !== 'function') return;
    const m = matchMedia(SMALL);
    const on = () => (small = m.matches);
    m.addEventListener?.('change', on);
    return () => m.removeEventListener?.('change', on);
  });
</script>

{#if part === 'flow'}
  {#if none}
    <p class="banner info" role="status" data-testid="banner-noprinter">
      <WifiOffIcon class="icon" aria-hidden="true" />
      <span>{none.banner}</span>
    </p>
  {/if}
{:else}
{#if app.problem}
  <p class="banner fault" role="alert" data-testid="banner-problem">
    <OctagonAlertIcon class="icon" aria-hidden="true" /><span>{app.problem}</span>
  </p>
{/if}
{#if none}
  <!-- A recording: its line is in the flow part; no link banner. -->
{:else if app.link === 'reconnecting' && !app.everOpen}
  <p class="banner warn" role="status" data-testid="banner-link">
    <WifiOffIcon class="icon" aria-hidden="true" />
    <span>
      Cannot connect to the daemon; retrying{app.attempt > 1 ? ` (attempt ${app.attempt})` : ''}. This page talks to
      <code>ks-printer</code> on the port that served it.
    </span>
  </p>
{:else if app.link === 'reconnecting'}
  <p class="banner warn" role="status" data-testid="banner-link">
    <WifiOffIcon class="icon" aria-hidden="true" />
    <span>
      Lost the connection to the daemon; reconnecting{app.attempt > 1 ? ` (attempt ${app.attempt})` : ''}. This page talks to
      <code>ks-printer</code> on the port that served it. The printer's state is shown again once it is back.
    </span>
  </p>
{/if}
{#snippet faultWords()}
  <b>Faulted:</b> {machine?.reason ?? 'no reason given'}. Heaters are off and every device is halted.
  {#if machine?.release_in_s != null}The motors are released in {clock(machine.release_in_s)}.{/if}
  {#if machine?.fault_released}The motors are released.{/if}
  Nothing recovers by itself: fix the cause, then Recover.
{/snippet}
{#if faulted}
  <div class="banner fault" class:compact={small} class:open={small && faultOpen} role="alert" data-testid="banner-fault">
    <OctagonAlertIcon class="icon" aria-hidden="true" />
    {#if small}
      <button class="fwords" aria-expanded={faultOpen} onclick={() => (faultOpen = !faultOpen)} title={faultOpen ? 'Show less' : 'Show all of it'} data-testid="banner-fault-more">
        <span class="ftext">{@render faultWords()}</span>
        <ChevronDownIcon class="chev" aria-hidden="true" />
      </button>
    {:else}
      <span>{@render faultWords()}</span>
    {/if}
    <button
      class="act"
      disabled={recoverWhy !== null || app.isBusy('machine.recover')}
      title={recoverWhy ?? 'Clear the fault (its cause fixed); homing is needed again'}
      onclick={() => {
        if (recoverWhy === null && !app.isBusy('machine.recover')) void app.run('machine.recover', {});
      }}
      data-testid="banner-recover">Recover</button
    >
  </div>
{/if}
{#if config && !config.ok}
  <div class="banner fault" role="alert" data-testid="banner-config">
    <OctagonAlertIcon class="icon" aria-hidden="true" />
    <span class="grow">
      The config does not load ({config.file}):
      <ul>{#each config.errors as e, i (i)}<li>{e}</li>{/each}</ul>
    </span>
  </div>
{/if}
{#if lastError}
  <p class="banner warn" role="status" data-testid="banner-last-error">
    <TriangleAlertIcon class="icon" aria-hidden="true" /><span class="grow">{lastError}</span>
  </p>
{/if}
{#each app.failures as f (f)}
  {#if f.method === 'estop'}
    <!-- The emergency stop's failure: never a polite amber line (delta
         review finding 4); said at once, in the fault colour. -->
    <p class="banner fault" role="alert" data-testid="banner-failure" data-method={f.method}>
      <OctagonAlertIcon class="icon" aria-hidden="true" />
      <span class="grow" data-kind={f.kind}>
        {#if f.kind === 'refused'}
          <b>Emergency stop refused:</b> {f.message}. The printer may NOT be stopped: stop it at the machine.
        {:else if f.kind === 'unanswered'}
          <b>Emergency stop: no answer</b> ({f.message}). It was sent and may or may not have reached the daemon; the state shows whether it
          did once the connection is back. If in doubt, stop it at the machine.
        {:else}
          <b>Emergency stop NOT sent:</b> {f.message}. The printer was NOT stopped. Press the stop again once connected, or stop it at the
          machine.
        {/if}
      </span>
      <button class="close" onclick={() => app.dismiss(f)} aria-label="Dismiss"><XIcon class="size-4" aria-hidden="true" /></button>
    </p>
  {:else}
  <p class="banner warn" role="status" data-testid="banner-failure" data-method={f.method}>
    <TriangleAlertIcon class="icon" aria-hidden="true" />
    <span class="grow" data-kind={f.kind}>
      {#if f.kind === 'refused'}
        Refused: {f.method}: {f.message}
      {:else if f.kind === 'unanswered'}
        No answer to {f.method}: {f.message}. It was sent and may or may not have reached the daemon; the state shows whether it did once
        the connection is back.
      {:else}
        Not sent: {f.method}: {f.message}.
      {/if}
    </span>
    <button class="close" onclick={() => app.dismiss(f)} aria-label="Dismiss"><XIcon class="size-4" aria-hidden="true" /></button>
  </p>
  {/if}
{/each}
{/if}

<style>
  .banner {
    display: flex;
    align-items: flex-start;
    gap: var(--s2);
    margin: 0 0 var(--s3);
    padding: 10px var(--s3);
    border-radius: var(--r);
    border: 1px solid color-mix(in srgb, var(--tone) var(--tint-border), var(--surface));
    background: color-mix(in srgb, var(--tone) var(--tint), var(--surface));
    color: var(--text);
    line-height: 1.45;
  }
  .banner.fault {
    --tone: var(--state-fault);
  }
  /* The compact fault banner (a small screen): two lines of words, the
     rest on a tap; open, at most a quarter of the window. */
  .banner.compact {
    padding: 6px 10px;
    align-items: center;
  }
  .fwords {
    flex: 1 1 auto;
    min-width: 0;
    display: flex;
    align-items: flex-start;
    gap: 4px;
    padding: 0;
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .ftext {
    display: -webkit-box;
    -webkit-box-orient: vertical;
    -webkit-line-clamp: 2;
    line-clamp: 2;
    overflow: hidden;
  }
  .open .fwords {
    max-height: calc(25vh - 12px);
    overflow-y: auto;
  }
  .open .ftext {
    display: block;
    -webkit-line-clamp: unset;
    line-clamp: none;
  }
  .fwords :global(.chev) {
    flex: none;
    width: 16px;
    height: 16px;
    margin-top: 2px;
    color: var(--tone);
    transition: transform 0.15s;
  }
  .open .fwords :global(.chev) {
    transform: rotate(180deg);
  }
  /* Recover and the banners' other actions: the fault tone outlined on
     a tint, never the stop's filled red (the stop sits right above). */
  .act {
    flex: none;
    align-self: center;
    height: 30px;
    padding: 0 14px;
    border-radius: var(--radius-control);
    border: 1.5px solid var(--fault);
    background: var(--danger-bg);
    color: var(--danger-text);
    font: 600 13px var(--font);
    cursor: pointer;
  }
  .act:hover:not(:disabled) {
    background: var(--danger-bg-hover);
  }
  @media (pointer: coarse) {
    .act {
      height: 44px;
    }
    .fwords {
      min-height: 44px;
      align-items: center;
    }
    .close {
      min-width: 44px;
      min-height: 44px;
      justify-content: center;
      align-items: center;
      margin: -10px -10px -10px 0;
    }
  }
  .act:disabled {
    background: transparent;
    color: var(--text-3);
    border-style: dashed;
    border-color: var(--border);
    cursor: not-allowed;
  }
  .banner.warn {
    --tone: var(--state-warn);
  }
  .banner.info {
    --tone: var(--state-off);
  }
  .banner :global(.icon) {
    width: 18px;
    height: 18px;
    flex: none;
    margin-top: 1px;
    color: var(--tone);
  }
  ul {
    margin: var(--s1) 0 0;
    padding-left: var(--s5);
    font-family: var(--mono);
    font-size: var(--f-sm);
  }
  .grow {
    flex: 1;
    min-width: 0;
    overflow-wrap: anywhere;
  }
  .close {
    border: 0;
    background: transparent;
    color: var(--text-2);
    cursor: pointer;
    padding: 2px;
    border-radius: 4px;
    display: inline-flex;
  }
  .close:hover {
    color: var(--text);
    background: color-mix(in srgb, var(--tone) 20%, transparent);
  }
</style>
