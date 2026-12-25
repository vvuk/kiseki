<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The daemon refused to home or probe because the nozzle may rest on the
     bed (`App.onBed`): its words and the way out, a lift of 2 mm, which
     asks. Shown until Z was lifted or homed, in every panel that homes Z.
     Nothing while there is no such refusal. -->
<script lang="ts">
  import type { DaemonObj } from '../api/types';
  import type { Objects } from '../api/objects';
  import type { App } from '../shell/app.svelte';
  import AskLine from './AskLine.svelte';
  import { Ask } from './ask.svelte';
  import { JOB_WHY, reasons, stateWhy } from './controls';

  let { app, objs }: { app: App; objs: Objects } = $props();
  const uid = $props.id();
  const text = $derived(app.onBed.text);
  const daemon = $derived(objs.get<DaemonObj>('daemon'));
  const why = $derived(
    reasons(stateWhy(app), daemon?.summary ?? null).move ??
      (daemon?.queue_running ? `${daemon.queue_running} is running` : null) ??
      (app.isBusy('machine.force_move') || app.isBusy('machine.home') ? 'A command is being sent' : null),
  );
  const ask = new Ask<null>(() => text !== null && why === null);
  function lift() {
    if (why === null && ask.take('lift')) void app.lift();
  }
</script>

{#if text !== null}
  <div class="rest" role="group" aria-label="The nozzle may be resting on the bed" data-testid="on-bed">
    <p role="status" data-testid="on-bed-text">{text}</p>
    <p><strong>Lift Z before you home again.</strong> The daemon may refuse only once.</p>
    <div><button class="btn primary big" disabled={why !== null} title={why} aria-describedby={why ? `${uid}-why` : undefined} onclick={() => ask.arm('lift', null)} data-testid="on-bed-lift">Lift Z 2 mm…</button></div>
    {#if why}<p class={why === JOB_WHY ? 'sr-only' : 'why'} id={`${uid}-why`}>{why}</p>{/if}
    {#if ask.is('lift')}
      <AskLine text="Lift the nozzle 2 mm off the bed? Z moves up only." yes="Lift" no="Cancel" danger={false} onyes={lift} onno={() => ask.withdraw()} testid="on-bed-ask" />
    {/if}
  </div>
{/if}

<style>
  .rest {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    padding: var(--s3);
    border-radius: var(--r);
    border: 1px solid var(--warn);
    background: color-mix(in srgb, var(--warn) 10%, var(--surface));
    font-size: var(--f-sm);
    min-width: 0;
  }
  p {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .why {
    color: var(--text-2);
  }
</style>
