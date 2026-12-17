<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- A flash job: its state and phase, the tool's log as it comes, Cancel
     while the tool has not started, and at the end the outcome with what
     to do when it did not end well. The job runs in the daemon: closing
     the page does not stop it. -->
<script lang="ts">
  import { afterFailure, boardOf, boardText, DAEMON_STOP_NOTE, elapsed, LINK_LOST_NOTE, noCancelReason, phaseText, stateText } from './flash';
  import type { FlashJob } from './types';

  let {
    job,
    lines,
    cancelling,
    connected = true,
    oncancel,
    ondismiss,
  }: {
    job: FlashJob;
    lines: string[];
    cancelling: boolean;
    /** The page's link to the daemon is open. */
    connected?: boolean;
    oncancel: () => void;
    ondismiss: () => void;
  } = $props();

  const tag = $derived(stateText(job.state));
  const help = $derived(afterFailure(job));
  const board = $derived(boardOf(job));
  let pre = $state<HTMLPreElement | null>(null);
  let follow = $state(true);

  // Keep the newest line in view unless the user scrolled up.
  $effect(() => {
    void lines.length;
    if (pre && follow) pre.scrollTop = pre.scrollHeight;
  });
</script>

<div class="card job" data-testid="flash-job" data-state={job.state} data-phase={job.phase}>
  <div class="head">
    <h3>Flash of {job.device} <span class="dim small mono">{job.id}</span></h3>
    <span class="tag {tag.tone}" data-testid="flash-job-state">{tag.text}</span>
    {#if job.state === 'running'}<span class="small" data-testid="flash-job-phase">{phaseText(job.phase)}</span>{/if}
    {#if board}<span class="tag {boardText(board).tone}" data-testid="flash-job-board" data-board={board}>{boardText(board).text}</span>{/if}
    <span class="small dim">{elapsed(job.elapsed_s)}</span>
    <span class="sp"></span>
    {#if job.state === 'running'}
      <button class="btn sm" disabled={!job.cancellable || cancelling} title={job.cancellable ? 'Stop before ks-fw starts: nothing is written' : noCancelReason(job)} onclick={oncancel} data-testid="flash-cancel">
        {cancelling ? 'Cancelling…' : 'Cancel'}
      </button>
    {:else}
      <button class="btn sm" onclick={ondismiss} data-testid="flash-dismiss">Close</button>
    {/if}
  </div>
  {#if job.adopted && job.state === 'running'}
    <p class="small muted">The daemon restarted while this flash ran, and ks-fw survived it: the daemon follows it; the printer session comes up after it.</p>
  {/if}
  {#if job.state === 'running' && job.phase === 'flashing'}
    {#if connected}
      <p class="small muted">The flash runs in the daemon: closing this page does not stop it. The printer session is down until it ends.</p>
      <p class="small warn" data-testid="flash-job-stop-note">{DAEMON_STOP_NOTE}</p>
    {:else}
      <p class="small fault" data-testid="flash-job-link-lost">{LINK_LOST_NOTE}</p>
    {/if}
  {/if}
  <pre class="mono log" bind:this={pre} onscroll={() => pre && (follow = pre.scrollTop + pre.clientHeight >= pre.scrollHeight - 8)} data-testid="flash-log">{lines.join('\n') || '(no output yet)'}</pre>
  {#if job.message}
    <p class={job.state === 'ok' ? 'ok' : job.state === 'cancelled' ? '' : 'fault'} data-testid="flash-job-message">{job.message}</p>
  {/if}
  {#if job.state === 'ok' && job.matches === true}
    <p class="small ok" data-testid="flash-job-matches">The device came back with the build the config needs.</p>
  {/if}
  {#if help.length > 0}
    <h4>What to do now</h4>
    <ul class="small" data-testid="flash-job-help">
      {#each help as h (h)}<li>{h}</li>{/each}
    </ul>
    <p class="small dim">See <span class="mono">docs/user/05-flashing.md</span>, "Flashing from the Setup page", "What can go wrong" for your method, and "Troubleshooting".</p>
  {/if}
</div>

<style>
  .job {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
  }
  .head h3 {
    margin: 0;
    font-size: var(--f-md);
  }
  .sp {
    flex: 1;
  }
  .log {
    margin: 0;
    padding: 8px;
    height: 240px;
    overflow: auto;
    background: var(--surface-2);
    border: 1px solid var(--border);
    border-radius: var(--r);
    white-space: pre-wrap;
    word-break: break-all;
    font-size: var(--f-sm);
  }
  h4 {
    margin: var(--s2) 0 0;
    font-size: var(--f-sm);
  }
  .ok {
    color: color-mix(in srgb, var(--ok) var(--tone-ink), var(--text));
  }
  .fault {
    color: color-mix(in srgb, var(--fault) var(--tone-ink), var(--text));
  }
  .warn {
    color: color-mix(in srgb, var(--warn) var(--tone-ink), var(--text));
  }
</style>
