<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Job: the running job or the last one, pause, resume, cancel, the
  // speed and flow factors and the live G-code offset. Ported from the
  // control page as it was (stage 2 redesigns it).
  import FactorControls from '../../control/FactorControls.svelte';
  import { jobStatus } from '../../api/objects';
  import { enabled } from '../../control/controls';
  import { Actions } from '../../control/actions';
  import { clock, dash, fmt, pct } from '../../monitor/format';
  import type { PanelProps } from '../types';
  import type { DaemonObj, GcodeOffsetObj, JobObj, JobReportObj, Summary } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  const act = $derived(new Actions(app));

  const o = $derived(objs);
  const summary = $derived<Summary | null>(o.get<DaemonObj>('daemon')?.summary ?? null);
  const offset = $derived(o.get<GcodeOffsetObj>('gcode_offset'));
  const lastJob = $derived(o.get<JobReportObj>('last_job')?.status ?? null);
  const open = $derived(app.link === 'open' && !app.problem);
  const en = $derived(enabled(open ? summary : null));
  const job = $derived(jobStatus(o.get<JobObj>('job')));
  // X/Y offset entry (blank: that axis stays).
  let offX = $state<number | null>(null);
  let offY = $state<number | null>(null);
</script>

<div class="cp">
  {#if job}
    <p class="jobline"><b>{job.name}</b> <span class="chip">{job.state}</span>{#if job.waiting} {job.waiting}{/if}</p>
    <progress max="1" value={job.progress ?? 0} aria-label="Job progress"></progress>
    <p class="num stats">
      <span>{pct(job.progress, 1)}</span>
      <span>line {job.line} of {job.total_lines ?? dash}</span>
      <span>layer {job.layer ?? dash}</span>
      <span>elapsed {clock(job.elapsed_s)}</span>
      <span>left {clock(job.remaining_s)}</span>
    </p>
  {:else}
    <p class="muted">No job. Start one from the Files panel.</p>
    {#if lastJob}
      {@const l = lastJob}
      <p class="jobline">
        Last: <b>{l.name}</b> <span class="chip" class:fault={l.state === 'failed'} class:warn={l.state === 'cancelled' || l.state === 'interrupted'}>{l.state}</span>
        <span class="num">line {l.line} of {l.total_lines ?? dash}{#if l.layer != null}, layer {l.layer}{/if}{#if l.z_mm != null}, Z {fmt(l.z_mm, 2)}{/if}, {clock(l.elapsed_s)}</span>
      </p>
      {#if l.state === 'interrupted'}<p class="reason">The daemon stopped during this job. It is not resumed; the machine came up with motors released and heaters off.</p>{/if}
      {#if l.reason}<p class="reason">{l.reason}</p>{/if}
    {/if}
  {/if}
  <div class="row">
    <button disabled={!open || job?.state !== 'running'} onclick={() => app.run('job.pause', {})}>Pause</button>
    <button disabled={!open || (job?.state !== 'paused' && job?.state !== 'pausing')} onclick={() => app.run('job.resume', {})}>Resume</button>
    <button disabled={!open || !job} onclick={() => app.run('job.cancel', {})}>Cancel</button>
  </div>
  <div class="own"><FactorControls {app} {objs} enabled={en.heat} /></div>
  <div class="row offset">
    <span title="Live G-code offset: applies at the next planned move, also while printing (one request per click, never re-sent)">
      G-code offset <span class="num">X {fmt(offset?.x, 3)} Y {fmt(offset?.y, 3)} Z {fmt(offset?.z, 3)}</span>
    </span>
  </div>
  <div class="row">
    Z
    {#each [-0.05, -0.01, 0.01, 0.05] as mm (mm)}
      <button disabled={!open || app.isBusy('gcode_offset.adjust')} onclick={() => act.adjustOffset('z', mm)}>{mm > 0 ? '+' : ''}{mm}</button>
    {/each}
    <label>X <input type="number" step="0.01" bind:value={offX} aria-label="X offset, mm" /></label>
    <label>Y <input type="number" step="0.01" bind:value={offY} aria-label="Y offset, mm" /></label>
    <button disabled={!open || app.isBusy('gcode_offset.set') || (offX == null && offY == null)} onclick={() => act.setOffsetXY(offX, offY)}>Set XY</button>
  </div>
</div>
