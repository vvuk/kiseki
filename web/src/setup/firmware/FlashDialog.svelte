<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Flash one device from the page: what will happen for its method, the
     tool's own plan (`ks-fw flash --dry-run`, run by the daemon) first, then
     the user types the device's name and presses Flash. The job itself is
     shown by the tab (`FlashJobPanel.svelte`). -->
<script lang="ts">
  import Modal from '../ui/Modal.svelte';
  import { asSetupError } from '../api';
  import type { FirmwareApi } from './api';
  import { confirmed, flashSteps } from './flash';
  import { methodGuide } from './logic';
  import type { FirmwareStatus, FlashJob, FlashPlan, FwDevice } from './types';

  let {
    api,
    status,
    device,
    onclose,
    onstarted,
  }: {
    api: FirmwareApi;
    status: FirmwareStatus;
    device: FwDevice;
    onclose: () => void;
    /** The job started (`null`: the answer was lost; it may run). */
    onstarted: (job: FlashJob | null) => void;
  } = $props();

  // svelte-ignore state_referenced_locally
  const auto = device.methods.find((m) => m.auto) ?? device.methods[0];
  // svelte-ignore state_referenced_locally
  const title = auto ? methodGuide(status, device, auto).title : 'none';
  // svelte-ignore state_referenced_locally
  const steps = flashSteps(device, auto?.id ?? '');

  let plan = $state.raw<FlashPlan | null>(null);
  let busy = $state<'plan' | 'start' | null>(null);
  let error = $state<string | null>(null);
  let typed = $state('');

  async function check(): Promise<void> {
    busy = 'plan';
    error = null;
    plan = null;
    typed = '';
    try {
      plan = await api.plan(device.name);
    } catch (e) {
      error = asSetupError(e).message;
    } finally {
      busy = null;
    }
  }

  async function flash(): Promise<void> {
    if (!plan) return;
    busy = 'start';
    error = null;
    try {
      onstarted(await api.start(device.name, plan.plan_hash));
    } catch (e) {
      const x = asSetupError(e);
      if (x.lost) {
        onstarted(null);
        return;
      }
      error = x.code === 'conflict' ? `${x.message}.` : x.message;
      if (x.code === 'conflict') plan = null;
    } finally {
      busy = null;
    }
  }
</script>

<Modal title={`Flash ${device.name}`} onclose={() => busy !== 'start' && onclose()} wide testid="flash-dialog">
  <p class="small">
    <b>{device.board}</b> ({device.chip}) by <b>{title}</b>, with the image of the build the config needs.
  </p>
  <ol class="small steps" data-testid="flash-steps">
    {#each steps as s (s)}<li>{s}</li>{/each}
  </ol>
  {#if !status.session}
    <p class="small muted" data-testid="flash-no-session">
      No printer session is up, so the daemon cannot read this board's heaters. Kiseki firmware turns its heaters off when it loses the host; a board that runs other firmware needs a first flash by hand.
    </p>
  {/if}

  <div class="row">
    <button class="btn" onclick={() => void check()} disabled={busy !== null} data-testid="flash-check">
      {busy === 'plan' ? 'Checking…' : plan ? 'Check again' : 'Check what would be flashed'}
    </button>
    <span class="small dim">Runs <span class="mono">ks-fw flash --dry-run</span>: nothing is touched.</span>
  </div>
  {#if plan}
    <pre class="mono plan" data-testid="flash-plan">{plan.plan || '(no output)'}</pre>
    {#if !plan.ok}
      <p class="banner fault" role="alert" data-testid="flash-plan-failed">
        ks-fw's dry run failed (exit status {plan.exit ?? 'none'}): it would not flash this device. Its output above says why.
      </p>
    {:else}
      <label class="confirm">
        <span class="small">Type <b class="mono">{device.name}</b> to confirm:</span>
        <input class="mono" bind:value={typed} autocomplete="off" spellcheck="false" data-testid="flash-confirm" />
      </label>
    {/if}
  {/if}
  {#if error}<p class="banner fault" role="alert" data-testid="flash-error">{error}</p>{/if}

  <div class="row end">
    <button class="btn" onclick={onclose} disabled={busy === 'start'}>Close</button>
    <button
      class="btn danger"
      disabled={!plan?.ok || !confirmed(typed, device.name) || busy !== null}
      onclick={() => void flash()}
      data-testid="flash-go"
      title={!plan ? 'Check what would be flashed first' : ''}
    >
      {busy === 'start' ? 'Starting…' : `Flash ${device.name}`}
    </button>
  </div>
</Modal>

<style>
  .steps li {
    margin-bottom: 4px;
  }
  .row {
    display: flex;
    gap: var(--s2);
    align-items: center;
    flex-wrap: wrap;
  }
  .row.end {
    justify-content: flex-end;
  }
  .plan {
    margin: 0;
    padding: 8px;
    max-height: 320px;
    overflow: auto;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r);
    white-space: pre-wrap;
    word-break: break-all;
    font-size: var(--f-sm);
  }
  .confirm {
    display: flex;
    gap: var(--s2);
    align-items: center;
  }
  .confirm input {
    flex: none;
    width: 16em;
    max-width: 16em;
  }
</style>
