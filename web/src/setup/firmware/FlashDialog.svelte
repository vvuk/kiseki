<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The flash window, from the plan to the result: a status line, a console
     box and a row of buttons that keep their size and place, so only the
     text changes. It runs the tool's plan (`ks-fw flash --dry-run`) as it
     opens; Flash starts the job, whose log then fills the same box. The job
     runs in the daemon: closing the window or the page does not stop it. -->
<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Modal from '../ui/Modal.svelte';
  import { asSetupError } from '../api';
  import type { Tone } from '../words';
  import type { FirmwareApi } from './api';
  import { afterFailure, boardOf, boardText, elapsed, flashedText, phaseText, stateText } from './flash';
  import type { FlashJob, FlashPlan } from './types';

  let {
    api,
    device,
    session,
    job,
    lines,
    jobError,
    connected,
    cancelling,
    oncancel,
    onclose,
    onstart,
  }: {
    api: FirmwareApi;
    device: string;
    /** A printer session is up (the daemon can read the board's heaters). */
    session: boolean;
    /** The job this window shows; `null` before Flash is pressed. */
    job: FlashJob | null;
    lines: string[];
    jobError: string | null;
    /** The page's link to the daemon is open. */
    connected: boolean;
    cancelling: boolean;
    oncancel: () => void;
    onclose: () => void;
    /** Start the plan with this hash; throws when it did not start or the
     *  answer was lost. */
    onstart: (planHash: string) => Promise<void>;
  } = $props();

  let plan = $state.raw<FlashPlan | null>(null);
  let busy = $state<'plan' | 'start' | null>(null);
  let error = $state<string | null>(null);

  // Flash can be pressed only a moment after its plan came: the second click
  // of a double click on the same place must not confirm a plan nobody read.
  const ARM_MS = 1000;
  let armed = $state(false);
  let arming: ReturnType<typeof setTimeout> | undefined;
  onDestroy(() => clearTimeout(arming));

  async function check(note: string | null = null): Promise<void> {
    busy = 'plan';
    error = note;
    plan = null;
    armed = false;
    clearTimeout(arming);
    try {
      plan = await api.plan(device);
      arming = setTimeout(() => (armed = true), ARM_MS);
    } catch (e) {
      error = asSetupError(e).message;
    } finally {
      busy = null;
    }
  }

  async function flash(p: FlashPlan): Promise<void> {
    busy = 'start';
    error = null;
    try {
      await onstart(p.plan_hash);
    } catch (e) {
      const x = asSetupError(e);
      if (x.lost) {
        plan = null;
        error = 'The daemon did not answer: the flash may have started.';
      } else if (x.code === 'conflict') {
        // The plan is not the one shown any more: show the new one.
        await check(x.message);
      } else {
        error = x.message;
      }
    } finally {
      busy = null;
    }
  }

  onMount(() => {
    if (!job) void check();
  });

  const ready = $derived(!job && busy === null && plan?.ok ? plan : null);
  const board = $derived(job ? boardOf(job) : null);
  const help = $derived(job ? afterFailure(job) : []);
  const line = $derived.by((): { tag: string; tone: Tone; text: string } => {
    if (job) {
      const s = stateText(job.state);
      if (job.state !== 'running') {
        return { tag: s.text, tone: s.tone, text: job.state === 'ok' ? flashedText(job) : board ? boardText(board).text : '' };
      }
      if (!connected) return { tag: 'connection lost', tone: 'fault', text: 'The flash may still run: do not switch the printer off.' };
      return { tag: s.text, tone: s.tone, text: phaseText(job.phase) };
    }
    if (busy === 'start') return { tag: 'starting', tone: 'warn', text: '' };
    if (busy === 'plan') return { tag: 'checking', tone: '', text: '' };
    if (!plan) return { tag: 'not ready', tone: 'fault', text: '' };
    if (!plan.ok) return { tag: 'cannot flash', tone: 'fault', text: `The dry run failed (exit status ${plan.exit ?? 'none'}).` };
    return { tag: 'ready', tone: 'ok', text: session ? 'Flashing ends the printer session.' : 'No printer session: heaters cannot be checked.' };
  });

  // The log's newest line stays in view unless the user scrolled up; a
  // failure shows from its message on, a plan or an error from its top.
  let box = $state<HTMLDivElement | null>(null);
  let outcome = $state<HTMLDivElement | null>(null);
  let follow = true;
  $effect(() => {
    void [lines, job?.state, jobError, plan, error];
    if (!box) return;
    if (!job) box.scrollTop = 0;
    else if (outcome && help.length > 0) box.scrollTop = outcome.offsetTop - box.offsetTop - 8;
    else if (follow) box.scrollTop = box.scrollHeight;
  });
</script>

<Modal title={`Flash ${device}`} onclose={() => busy !== 'start' && onclose()} wide testid="flash-dialog">
  <div class="line" role="status" data-testid="flash-job" data-state={job?.state} data-phase={job?.phase} data-board={board}>
    <span class="tag {line.tone}" data-testid="flash-job-state">{line.tag}</span>
    <span class="small" data-testid="flash-status">{line.text}</span>
  </div>

  <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
  <div
    class="box"
    role="region"
    aria-label="Output"
    tabindex="0"
    bind:this={box}
    onscroll={() => box && job && (follow = box.scrollTop + box.clientHeight >= box.scrollHeight - 8)}
  >
    {#if job}
      <pre class="mono" data-testid="flash-log">{lines.join('\n')}</pre>
      <div bind:this={outcome}>
        {#if job.message}<p class:fault={job.state !== 'ok' && job.state !== 'cancelled'} data-testid="flash-job-message">{job.message}</p>{/if}
        {#if help.length > 0}
          <ul data-testid="flash-job-help">
            {#each help as h (h)}<li>{h}</li>{/each}
            {#if board !== 'untouched'}<li>More in <span class="mono">docs/user/05-flashing.md</span>, "An interrupted flash".</li>{/if}
          </ul>
        {/if}
      </div>
      {#if jobError}<p class="fault" role="alert">{jobError}</p>{/if}
    {:else}
      {#if error}<p class="fault" role="alert" data-testid="flash-error">{error}</p>{/if}
      {#if plan}<pre class="mono" data-testid="flash-plan">{plan.plan || '(no output)'}</pre>{/if}
    {/if}
  </div>

  <div class="foot">
    <span class="small dim time">{job ? elapsed(job.elapsed_s) : ''}</span>
    {#if job?.state === 'running' && job.cancellable}
      <button class="btn" disabled={cancelling} onclick={oncancel} data-testid="flash-cancel">Cancel flash</button>
    {/if}
    <button class="btn" onclick={onclose} disabled={busy === 'start'} data-testid="flash-close">Close</button>
    {#if job || busy || ready}
      <button class="btn danger go" disabled={!ready || !armed} onclick={() => ready && void flash(ready)} data-testid="flash-go">Flash</button>
    {:else}
      <button class="btn go" onclick={() => void check()} data-testid="flash-check">Check again</button>
    {/if}
  </div>
</Modal>

<style>
  .line {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 24px;
  }
  /* The text goes below the tag, with room for two lines. */
  @media (max-width: 700px) {
    .line {
      flex-direction: column;
      align-items: flex-start;
      gap: 4px;
      min-height: 68px;
    }
  }
  .box {
    height: min(420px, 50vh);
    overflow: auto;
    padding: 8px;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r);
    font-size: var(--f-sm);
  }
  .box pre {
    margin: 0;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .box p,
  .box ul {
    margin: var(--s2) 0;
  }
  .box li {
    margin-bottom: 4px;
  }
  .fault {
    color: var(--danger-text);
  }
  .foot {
    display: flex;
    align-items: center;
    gap: var(--s2);
  }
  .time {
    margin-right: auto;
  }
  .foot .btn.go {
    min-width: 9em;
    background: transparent;
  }
</style>
