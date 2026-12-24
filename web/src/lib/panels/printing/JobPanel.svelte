<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Job. Basic: the file,
  // its state, a big percent and bar, elapsed, remaining, the clock time
  // it finishes, layer, height, the speed and flow factors, the current
  // object and how many are excluded; Pause, Resume, Cancel (Cancel asks
  // first unless switched off: `prefs.confirmCancel`). Without a job: the
  // last job's result, and Upload & Print (one file: uploaded, then its job
  // started). Advanced: the line and byte counters, and the last
  // job's report (heater holds, output). The factors and the G-code
  // offset are in Live tune.
  import PauseIcon from '@lucide/svelte/icons/pause';
  import PlayIcon from '@lucide/svelte/icons/play';
  import UploadIcon from '@lucide/svelte/icons/upload';
  import XIcon from '@lucide/svelte/icons/x';
  import { jobStatus } from '../../api/objects';
  import { onDestroy, tick } from 'svelte';
  import { reasons, stateWhy } from '../../control/controls';
  import { printUploadFor } from '../../control/print-upload.svelte';
  import LockLine from './LockLine.svelte';
  import AskLine from '../../control/AskLine.svelte';
  import { Ask } from '../../control/ask.svelte';
  import { dash, fmt } from '../../monitor/format';
  import { prefs } from '../../shell/prefs.svelte';
  import { timeLeft } from '../../shell/status';
  import Aside from '../Aside.svelte';
  import UploadBox from './UploadBox.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, FactorsObj, JobObj, JobReportObj, JobStatus, Summary } from '../../api/types';

  let { app, objs, view }: PanelProps = $props();
  const uid = $props.id();

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const jobObj = $derived(objs.get<JobObj>('job'));
  const job = $derived(jobStatus(jobObj));
  const report = $derived(objs.get<JobReportObj>('last_job'));
  const last = $derived(report?.status ?? null);
  const factors = $derived(objs.get<FactorsObj>('factors'));
  const blocked = $derived(stateWhy(app));
  const why = $derived(reasons(blocked, summary, job?.state ?? null));
  const lockId = $derived(`${uid}-lock`);

  // Upload & Print: the app's one, it outlives this panel.
  // svelte-ignore state_referenced_locally
  const upload = printUploadFor(app);
  const files = upload.files;
  onDestroy(upload.show());
  let box = $state<ReturnType<typeof UploadBox>>();
  const printId = $derived(`${uid}-print`);

  // Cancel asks first unless the browser's setting says not to: the
  // shared question (`control/ask.svelte.ts`), in place of the action
  // row, its safe button where Cancel was. The question is for one job in
  // one state (captured when armed): it is withdrawn when the job or its
  // state changes, when cancelling is no longer possible (the link
  // dropped, the job ended), after ASK_MS, on Esc, and when the panel is
  // mounted again (it is the panel's own state). Backing out puts the
  // focus on Cancel again.
  const jobKey = $derived(jobObj ? `${jobObj.id}:${jobObj.state}` : 'none');
  const jobName = $derived(job?.name ?? 'this job');
  const ask = new Ask<{ key: string; name: string }>((_, t) => !why.cancel && t.key === jobKey);
  let cancelBtn = $state<HTMLButtonElement | null>(null);
  function cancel() {
    if (why.cancel) return;
    if (prefs.confirmCancel) {
      ask.arm('cancel', { key: jobKey, name: jobName });
      return;
    }
    void app.run('job.cancel', {});
  }
  function confirmCancel() {
    if (why.cancel || !ask.take('cancel')) return;
    void app.run('job.cancel', {});
  }
  function keep() {
    ask.withdraw();
    void tick().then(() => cancelBtn?.focus());
  }

  /** The job's state in words and its colour. */
  const STATES: Record<string, [string, string]> = {
    idle: ['Starting', 'var(--state-busy)'],
    running: ['Printing', 'var(--state-printing)'],
    pausing: ['Pausing', 'var(--state-paused)'],
    paused: ['Paused', 'var(--state-paused)'],
    cancelling: ['Cancelling', 'var(--state-paused)'],
    done: ['Done', 'var(--ok)'],
    cancelled: ['Cancelled', 'var(--warn)'],
    failed: ['Failed', 'var(--fault)'],
    interrupted: ['Interrupted', 'var(--fault)'],
  };
  const stateOf = (s: string): [string, string] => STATES[s] ?? [s, 'var(--text-3)'];

  const percent = (j: JobStatus) => (j.progress != null && Number.isFinite(j.progress) ? Math.floor(j.progress * 100) : null);
  // The clock time the job ends: now plus the time left, refreshed each
  // minute (and whenever the time left changes).
  let now = $state(Date.now());
  $effect(() => {
    const t = setInterval(() => (now = Date.now()), 30_000);
    return () => clearInterval(t);
  });
  function finishAt(left: number | null): string | null {
    if (left == null || !Number.isFinite(left) || left < 0) return null;
    const d = new Date(now + left * 1000);
    const hm = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    const n = new Date(now);
    const day = (x: Date) => Date.UTC(x.getFullYear(), x.getMonth(), x.getDate());
    const days = Math.round((day(d) - day(n)) / 86_400_000);
    return days === 1 ? `${hm} tomorrow` : days > 1 ? `${hm} in ${days} days` : hm;
  }
  const objectLine = (j: JobStatus) => {
    if (j.waiting) return j.waiting;
    if (j.current_object) return `Printing object ${j.current_object}${j.object_count ? ` · ${j.object_count} labelled` : ''}`;
    if (j.object_count) return `${j.object_count} labelled objects`;
    return null;
  };
  const size = (b: number | null | undefined) => (b == null ? dash : b >= 1e6 ? `${(b / 1e6).toFixed(1)} MB` : b >= 1e3 ? `${(b / 1e3).toFixed(0)} kB` : `${b} B`);
  const thousands = (n: number | null | undefined) => (n == null ? dash : n.toLocaleString('en-US').replace(/,/g, ' '));
</script>

<Aside>
  {#if job}
    {@const [w, c] = stateOf(job.state)}
    <span class="pp-chip" style:--c={c} data-testid="job-state">{w}</span>
  {/if}
</Aside>

<div class="pp job">
  <LockLine reason={blocked} id={lockId} testid="job-lock" />
  <UploadBox bind:this={box} {files} blocked={why.print} testid="job-upload" print quiet={job !== null} send={(f) => void upload.print(f)} />
  {#if job}
    {@const p = percent(job)}
    <div class="head">
      <p class="name" title={job.name} data-testid="job-name">{job.name}</p>
      {#if objectLine(job)}<p class="sub">{objectLine(job)}</p>{/if}
    </div>
    <div class="big">
      <span class="pct m" data-testid="job-percent">{p ?? dash}<small>%</small></span>
      {#if finishAt(job.remaining_s)}<span class="finish">finishes about <b class="m" data-testid="job-finish">{finishAt(job.remaining_s)}</b></span>{/if}
    </div>
    <div
      class="bar"
      class:paused={job.state === 'paused' || job.state === 'pausing'}
      role="progressbar"
      aria-label="Job progress"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={p ?? undefined}
    >
      <span style:width={`${Math.min(100, Math.max(0, (job.progress ?? 0) * 100))}%`}></span>
    </div>
    <dl class="stats">
      <div><dt class="lbl">Elapsed</dt><dd class="m" data-testid="job-elapsed">{timeLeft(job.elapsed_s) ?? dash}</dd></div>
      <div><dt class="lbl">Remaining</dt><dd class="m" data-testid="job-remaining">{timeLeft(job.remaining_s) ?? dash}</dd></div>
      <div><dt class="lbl">Layer</dt><dd class="m">{job.layer ?? dash}</dd></div>
      <div><dt class="lbl">Height</dt><dd class="m">{fmt(job.z_mm, 2, 'mm')}</dd></div>
      <div title="The speed and flow factors (Live tune sets them); the daemon does not serve the toolhead's current speed">
        <dt class="lbl">Speed · flow</dt><dd class="m">{factors ? `${factors.speed}% · ${factors.flow}%` : dash}</dd>
      </div>
      <div title={job.excluded_objects.length ? job.excluded_objects.join(', ') : 'No object excluded'}>
        <dt class="lbl">Excluded</dt>
        <dd class="m" data-testid="job-excluded">{job.excluded_objects.length}{job.object_count ? ` of ${job.object_count}` : ''}</dd>
      </div>
    </dl>
    {#if job.reason}<p class="reason">{job.reason}</p>{/if}
  {:else}
    <div class="idle">
      <p class="none">No job is printing.</p>
      <p class="hint">Start one from the Files panel, or upload one here.</p>
      <div class="row start">
        <button
          class="btn primary"
          disabled={why.print !== null || files.uploading !== null || app.isBusy('job.start')}
          aria-describedby={blocked ? lockId : why.print ? printId : undefined}
          title={why.print ?? 'Upload a G-code file and print it at once'}
          onclick={() => box?.pick()}
          data-testid="job-upload"
        >
          <UploadIcon aria-hidden="true" />Upload & Print…
        </button>
      </div>
      {#if why.print && !blocked}<p class="pp-lockline" id={printId} data-testid="job-print-why">Print: {why.print}</p>{/if}
    </div>
    {#if last}
      {@const [w, c] = stateOf(last.state)}
      <div class="lastjob" data-testid="last-job">
        <span class="lbl">Last job</span>
        <div class="row">
          <p class="name grow" title={last.name}>{last.name}</p>
          <span class="pp-chip" style:--c={c}>{w}</span>
        </div>
        <p class="hint m">
          {timeLeft(last.elapsed_s) ?? dash}{#if last.layer != null} · layer {last.layer}{/if}{#if last.z_mm != null} · Z {fmt(last.z_mm, 2)}{/if}{#if last.progress != null} · {Math.floor(last.progress * 100)}%{/if}
        </p>
        {#if last.state === 'interrupted'}<p class="reason">The daemon stopped during this job. It is not resumed; the machine came up with motors released and heaters off.</p>{/if}
        {#if last.reason}<p class="reason">{last.reason}</p>{/if}
      </div>
    {/if}
  {/if}

  {#if view === 'advanced'}
    {#if job}
      <div class="sect">
        <span class="lbl">Counters</span>
        <dl class="kv">
          <div><dt>Line</dt><dd>{thousands(job.line)} of {thousands(job.total_lines)}</dd></div>
          <div title="Lines read ahead of the one running (the lookahead)"><dt>Read to line</dt><dd>{thousands(job.read_line)}</dd></div>
          <div><dt>Bytes</dt><dd>{size(job.bytes)} of {size(job.total_bytes)}</dd></div>
          <div><dt>Paused for</dt><dd>{timeLeft(job.paused_s) ?? dash}</dd></div>
        </dl>
      </div>
    {/if}
    <div class="sect" data-testid="job-report">
      <span class="lbl">{job ? "The last job's report" : 'Report'}</span>
      {#if report?.heaters?.length}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="scroll-cue" role="region" tabindex="0" aria-label="Heater holds">
          <table class="holds">
            <thead><tr><th>Heater</th><th>Target</th><th title="The lowest and highest reading against the target once it settled">Held within</th><th>Samples</th></tr></thead>
            <tbody>
              {#each report.heaters as h (h.name)}
                <tr>
                  <td>{h.name}</td>
                  <td class="m">{h.target != null ? `${Math.round(h.target)}°` : dash}</td>
                  <td class="m">{h.min != null && h.max != null ? `${h.min >= 0 ? '+' : ''}${h.min.toFixed(1)} … ${h.max >= 0 ? '+' : ''}${h.max.toFixed(1)}°` : dash}</td>
                  <td class="m">{h.samples}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <p class="hint">No heater holds{report?.status ? '' : ': no job has finished since the daemon started'}.</p>
      {/if}
      {#if report?.output?.length}
        <pre class="out" data-testid="job-output">{report.output.join('\n')}</pre>
      {/if}
      {#if job}<p class="hint">The running job's holds and output come with its report when it ends.</p>{/if}
    </div>
  {/if}

  <div class="actions push">
    {#if ask.is('cancel') && ask.target}
      <AskLine
        text={`Cancel ${ask.target.name}? Heaters go off; it cannot be resumed.`}
        yes="Cancel the job"
        no="Keep printing"
        wide
        onyes={confirmCancel}
        onno={keep}
        testid="job-cancel-ask"
      />
    {:else}
      <div class="row">
        {#if job?.state === 'paused' || job?.state === 'pausing'}
          <button class="btn primary grow" disabled={why.resume !== null || app.isBusy('job.resume')} aria-describedby={blocked ? lockId : undefined} title={why.resume ?? 'Resume the job'} onclick={() => app.run('job.resume', {})} data-testid="job-resume">
            <PlayIcon aria-hidden="true" />Resume
          </button>
        {:else}
          <button class="btn primary grow" disabled={why.pause !== null || app.isBusy('job.pause')} aria-describedby={blocked ? lockId : undefined} title={why.pause ?? 'Pause after the move under way'} onclick={() => app.run('job.pause', {})} data-testid="job-pause">
            <PauseIcon aria-hidden="true" />Pause
          </button>
        {/if}
        <button class="btn ghost grow" bind:this={cancelBtn} disabled={why.cancel !== null || app.isBusy('job.cancel')} aria-describedby={blocked ? lockId : undefined} title={why.cancel ?? 'Cancel the job'} onclick={cancel} data-testid="job-cancel">
          <XIcon aria-hidden="true" />{prefs.confirmCancel ? 'Cancel…' : 'Cancel'}
        </button>
      </div>
    {/if}
  </div>
</div>

<style>
  .head {
    display: flex;
    flex-direction: column;
    gap: 2px;
    min-width: 0;
  }
  .name {
    font-weight: 600;
    font-size: 15px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .sub {
    font-size: var(--f-sm);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .big {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s3);
  }
  .pct {
    font-size: 40px;
    font-weight: 700;
    line-height: 1;
    letter-spacing: -0.02em;
  }
  .pct small {
    font-size: 18px;
    font-weight: 600;
    color: var(--text-2);
    margin-left: 2px;
  }
  .finish {
    font-size: var(--f-sm);
    color: var(--text-2);
    white-space: nowrap;
  }
  .finish b {
    color: var(--text);
    font-weight: 500;
  }
  .bar {
    height: 8px;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
    flex: none;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
    border-radius: 999px;
    transition: width 0.4s;
  }
  .bar.paused span {
    background: var(--warn);
  }
  .stats {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--s3) var(--s4);
    margin: 4px 0 0;
  }
  .stats dt {
    margin-bottom: 2px;
  }
  .stats dd {
    margin: 0;
    font-size: 16px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @media (max-width: 899px) {
    .stats dd {
      white-space: normal;
    }
  }
  .reason {
    font-size: var(--f-sm);
    color: var(--fault);
  }
  .idle {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: var(--s2) 0;
  }
  .start {
    margin-top: var(--s2);
  }
  .none {
    font-size: 15px;
    font-weight: 600;
  }
  .lastjob {
    display: flex;
    flex-direction: column;
    gap: 4px;
    padding: var(--s3);
    border: 1px solid var(--border);
    border-radius: var(--r);
    background: var(--surface-2);
    min-width: 0;
  }
  .lastjob .name {
    font-size: 14px;
  }
  .holds {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--f-sm);
  }
  .holds th {
    text-align: left;
    font-weight: 500;
    color: var(--text-3);
    padding: 4px 6px 4px 0;
  }
  .holds td {
    padding: 4px 6px 4px 0;
    border-top: 1px solid var(--grid);
  }
  .out {
    margin: 0;
    max-height: 160px;
    overflow: auto;
    padding: var(--s2);
    border-radius: 6px;
    background: var(--bg);
    border: 1px solid var(--grid);
    font: 12px/1.5 var(--mono);
    white-space: pre-wrap;
    color: var(--text-2);
  }
  .actions {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    padding-top: var(--s2);
  }
  .actions .grow {
    flex: 1 1 0;
  }
  /* Narrow: smaller figures (the state chip leaves the header); narrower
     still, two columns; very narrow: the finish time under the percent. */
  @container frame (max-width: 340px) {
    .pp-chip[data-testid='job-state'] {
      display: none;
    }
  }
  @container panel (max-width: 340px) {
    .stats {
      gap: var(--s2) var(--s3);
    }
    .stats dd {
      font-size: 14px;
    }
    .pct {
      font-size: 32px;
    }
  }
  @container panel (max-width: 260px) {
    .stats {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  @container panel (max-width: 240px) {
    .big {
      flex-direction: column;
      align-items: flex-start;
      gap: 2px;
    }
  }
</style>
