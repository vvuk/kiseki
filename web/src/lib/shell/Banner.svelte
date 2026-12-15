<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Under the top bar on every tab: why the page cannot use the daemon, a
  // lost connection, a fault with its reason, and the refusal of a request
  // the shell sent (the emergency stop): refused, or its answer lost with
  // the connection (it may have reached the daemon), or not sent.
  import TriangleAlertIcon from '@lucide/svelte/icons/triangle-exclamation-point';
  import WifiOffIcon from '@lucide/svelte/icons/wifi-off';
  import OctagonAlertIcon from '@lucide/svelte/icons/octagon-exclamation-point';
  import XIcon from '@lucide/svelte/icons/x';
  import { clock } from '../monitor/format';
  import type { MachineObj } from '../api/types';
  import type { App } from './app.svelte';

  let { app }: { app: App } = $props();

  const machine = $derived(app.objs.get<MachineObj>('machine'));
  const faulted = $derived(app.summary === 'faulted');
</script>

{#if app.problem}
  <p class="banner fault" role="alert" data-testid="banner-problem">
    <OctagonAlertIcon class="icon" aria-hidden="true" /><span>{app.problem}</span>
  </p>
{/if}
{#if app.link === 'reconnecting'}
  <p class="banner warn" role="status" data-testid="banner-link">
    <WifiOffIcon class="icon" aria-hidden="true" />
    <span>
      Lost the connection to the daemon; reconnecting{app.attempt > 1 ? ` (attempt ${app.attempt})` : ''}. This page talks to
      <code>ks-printer</code> on the port that served it. The printer's state is shown again once it is back.
    </span>
  </p>
{/if}
{#if faulted}
  <p class="banner fault" role="alert" data-testid="banner-fault">
    <OctagonAlertIcon class="icon" aria-hidden="true" />
    <span>
      <b>Faulted:</b> {machine?.reason ?? 'no reason given'}. Heaters are off and every device is halted.
      {#if machine?.release_in_s != null}The motors are released in {clock(machine.release_in_s)}.{/if}
      {#if machine?.fault_released}The motors are released.{/if}
      Nothing recovers by itself: fix the cause, then Recover (Control tab).
    </span>
  </p>
{/if}
{#if app.failure}
  <p class="banner warn" role="status" data-testid="banner-failure">
    <TriangleAlertIcon class="icon" aria-hidden="true" />
    <span class="grow" data-kind={app.failure.kind}>
      {#if app.failure.kind === 'refused'}
        Refused: {app.failure.method}: {app.failure.message}
      {:else if app.failure.kind === 'unanswered'}
        No answer to {app.failure.method}: {app.failure.message}. It was sent and may or may not have reached the daemon; the state shows
        whether it did once the connection is back.
      {:else}
        Not sent: {app.failure.method}: {app.failure.message}.
      {/if}
    </span>
    <button class="close" onclick={() => (app.failure = null)} aria-label="Dismiss"><XIcon class="size-4" aria-hidden="true" /></button>
  </p>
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
  .banner.warn {
    --tone: var(--state-warn);
  }
  .banner :global(.icon) {
    width: 18px;
    height: 18px;
    flex: none;
    margin-top: 1px;
    color: var(--tone);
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
