<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Eddy-probe calibration (user decision 2026-12-02, ksk-nbu7): start,
  // move the nozzle down to the bed, confirm. Every step is taken from the
  // daemon's objects.
  import { onDestroy, onMount } from 'svelte';
  import { useApp } from '../shell/app.svelte';
  import { clock, dash, fmt } from '../monitor/format';
  import { EddyCalView, Z_DOWN, Z_UP, zLabel, type EddyStep } from './eddy.svelte';
  import { stopPress } from '../shell/stop-press';

  let { view = new EddyCalView(useApp()), autostart = true }: { view?: EddyCalView; autostart?: boolean } = $props();
  onMount(() => {
    if (autostart) view.start();
  });
  onDestroy(() => {
    if (autostart) view.stop();
  });

  const daemon = $derived(view.daemon);
  const e = $derived(view.eddy);
  const step = $derived<EddyStep>(view.step);
  const ok = $derived(view.ready);
  const linked = $derived(view.linked);
  const idle = $derived(daemon?.summary === 'idle');
  const m = $derived(view.machine);
  const th = $derived(view.toolhead);
  const xyHomed = $derived(!!m && !!th && th.homed.x && th.homed.y);
  const ready = $derived(m?.state === 'ready');
  const zOk = $derived(ok && idle);
  const readingAge = $derived(view.readingAge);
  const result = $derived(e?.last_result ?? null);
  const cal = $derived(view.accepted?.calibration ?? result?.calibration ?? null);
  const sweep = $derived(e?.sweep ?? null);
</script>

<div class="head">
  <div class="who">
    <span class="chip {view.link === 'open' ? 'ok' : 'warn'}">{view.link === 'open' ? 'connected' : view.link === 'connecting' ? 'connecting' : `daemon away (attempt ${view.attempt})`}</span>
    {#if daemon}<span class="chip">{daemon.summary}</span>{/if}
    {#if m}<span class="chip">{m.state}</span>{/if}
    {#if !view.live}<span class="chip warn" role="status" title={view.staleWhy ?? ''}>values not live</span>{/if}
  </div>
  <button class="stop" disabled={view.link !== 'open'} data-testid="estop" use:stopPress={() => view.estop()} title="Heaters off, every device halted; the motors stay enabled">
    Emergency stop
  </button>
</div>

{#if view.problem}<p class="banner" role="alert">{view.problem}</p>{/if}
{#if view.link === 'reconnecting'}
  <p class="banner warn" role="status">The daemon does not answer. Nothing is sent again when it is back: the page reads the state and you press again.</p>
{/if}
{#if view.note}<p class="banner note" role="status">{view.note}</p>{/if}
{#if view.failure}<p class="banner warn" role="status">{view.failure}</p>{/if}

{#if step === 'none'}
  <p class="muted">
    {#if !daemon}Waiting for the daemon's state.{:else if !m}No machine: the daemon is {daemon.summary}.{:else}This printer has no eddy probe in its config.{/if}
  </p>
{:else if e}
  {#if e.problem}<p class="banner warn" role="status">Probe: {e.problem}</p>{/if}

  {#if step === 'start'}
    {#if e.closed}<p class="banner warn" role="status" data-testid="closed">The last session ended without a result: {e.closed}</p>{/if}
    <section class="card" aria-labelledby="h-start">
      <h3 id="h-start">Step 1: start</h3>
      <p>Move the sensor over the bed, then start.</p>
      {#if !idle}<p class="muted">The daemon is {daemon?.summary}: calibration needs it idle.</p>{/if}
      {#if !xyHomed}
        <div class="row secondary">
          <span class="muted">Start needs X and Y homed.</span>
          {#if !ready}<button disabled={!ok || !idle} onclick={() => view.enable()}>Enable motors</button>{/if}
          <button disabled={!ok || !idle || !ready} onclick={() => view.home(['x', 'y'])}>Home X Y</button>
        </div>
      {/if}
      <div class="row">
        <button class="primary big" data-testid="start" disabled={!ok || !idle || !xyHomed} onclick={() => view.begin()}>Start eddy sensor calibration</button>
      </div>
    </section>
  {:else if step === 'lower'}
    <section class="card" aria-labelledby="h-lower">
      <h3 id="h-lower">Step 2: move the nozzle down to the bed</h3>
      <p>Move the nozzle down until it just touches the bed, then confirm. Each button moves Z by that many millimetres; nothing stops a move at the bed.</p>
      <div class="zgrid" data-testid="z-up" role="group" aria-label="Z up">
        {#each Z_UP as mm (mm)}
          <button class="z" disabled={!zOk} onclick={() => view.moveZ(mm)}>{zLabel(mm)}</button>
        {/each}
      </div>
      <div class="zgrid" data-testid="z-down" role="group" aria-label="Z down">
        {#each Z_DOWN as mm (mm)}
          <button class="z" disabled={!zOk} onclick={() => view.moveZ(mm)}>{zLabel(mm)}</button>
        {/each}
      </div>
      <dl class="facts">
        <div>
          <dt>Probe reading (at start)</dt>
          <dd class="mono" data-testid="reading">{e.last_reading?.text ?? dash}{#if readingAge != null} <span class="muted">({clock(readingAge)} ago)</span>{/if}</dd>
        </div>
      </dl>
      <div class="row">
        <button class="primary big" data-testid="confirm" disabled={!zOk || view.moving > 0} onclick={() => view.accept()}>Confirm: the nozzle touches the bed</button>
        <button data-testid="abort" disabled={!linked} onclick={() => view.abort()}>Abort</button>
      </div>
    </section>
  {:else if step === 'sweeping'}
    <section class="card" aria-labelledby="h-sweep">
      <h3 id="h-sweep">Step 3: calibrating</h3>
      {#if sweep}
        <progress max={sweep.total} value={sweep.index}></progress>
        <p class="num" data-testid="sweep">Point {sweep.index} of {sweep.total}, Z {fmt(sweep.z, 3, 'mm')}</p>
      {:else}
        <p class="muted">Starting the calibration moves.</p>
      {/if}
      <div class="row">
        <button class="danger" disabled={view.link !== 'open'} onclick={() => view.stopSweep()}>Stop</button>
      </div>
    </section>
  {:else if step === 'result'}
    <section class="card" aria-labelledby="h-result" data-testid="result">
      <h3 id="h-result">{result?.ok === false && !view.accepted ? 'Not calibrated' : 'Calibrated'}</h3>
      {#if result && !view.accepted}<p class:err={!result.ok}>{result.message}</p>{/if}
      {#if cal}
        <dl class="facts">
          <div><dt>Points</dt><dd class="num">{cal.points}</dd></div>
          <div><dt>Range</dt><dd class="num">{fmt(cal.range_mm[0], 3)} to {fmt(cal.range_mm[1], 3, 'mm')}</dd></div>
          <div><dt>RMS</dt><dd class="num">{fmt(cal.rms_mm, 4, 'mm')}</dd></div>
          <div><dt>Largest residual</dt><dd class="num">{fmt(cal.max_residual_mm, 4, 'mm')}</dd></div>
        </dl>
      {/if}
      {#if view.accepted}
        {#if view.accepted.warnings.length}
          <ul class="warnings">{#each view.accepted.warnings as w, i (i)}<li>{w}</li>{/each}</ul>
        {/if}
        <p>Written to <code>{view.accepted.file}</code>.</p>
      {/if}
      <div class="row">
        {#if cal}<button class="primary big" disabled={!ok || !idle} onclick={() => view.home(['z'])}>Home Z</button>{/if}
        <button disabled={!ok} onclick={() => view.done()}>Done</button>
      </div>
      {#if cal}<p class="muted">Z is not homed after calibrating: home it now with the new calibration.</p>{/if}
    </section>
  {/if}
{/if}

<style>
  .head {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s3);
    flex-wrap: wrap;
    margin-bottom: var(--s3);
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  .chip {
    font-size: var(--f-sm);
    padding: 2px var(--s2);
    border-radius: 999px;
    border: 1px solid var(--border);
    color: var(--text-2);
    white-space: nowrap;
  }
  .chip.ok {
    color: var(--ok);
    border-color: color-mix(in srgb, var(--ok) 40%, var(--border));
  }
  .chip.warn {
    color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 50%, var(--border));
  }
  .banner {
    padding: var(--s3) var(--s4);
    border-radius: var(--r);
    margin: 0 0 var(--s4);
    border: 1px solid var(--fault);
    color: var(--fault);
    background: color-mix(in srgb, var(--fault) 10%, var(--surface));
    overflow-wrap: anywhere;
  }
  .banner.warn {
    border-color: var(--warn);
    color: var(--warn);
    background: color-mix(in srgb, var(--warn) 10%, var(--surface));
  }
  .banner.note {
    border-color: var(--border);
    color: var(--text);
    background: var(--surface-2);
  }
  .card {
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: var(--s3) var(--s4) var(--s4);
    box-shadow: var(--shadow);
    display: flex;
    flex-direction: column;
    gap: var(--s3);
    max-width: 760px;
  }
  h3 {
    margin: 0;
    font-size: var(--f-lg);
  }
  p {
    margin: 0;
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: center;
  }
  .secondary {
    border-top: 1px solid var(--grid);
    padding-top: var(--s3);
  }
  button {
    font: inherit;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s3);
    min-height: 34px;
    cursor: pointer;
  }
  button:hover:not(:disabled) {
    background: var(--surface-2);
  }
  button:focus-visible {
    outline: 3px solid color-mix(in srgb, var(--accent) 60%, transparent);
    outline-offset: 2px;
  }
  button:disabled {
    color: var(--text-3);
    cursor: not-allowed;
    opacity: 0.6;
  }
  button.primary:not(:disabled) {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--accent-fg);
  }
  /* This procedure's stop: the fault tone outlined on a tint, never the
     emergency stop's filled red (the page's own "Emergency stop" above
     is the one filled red button). */
  button.danger:not(:disabled) {
    background: var(--danger-bg);
    border: 1.5px solid var(--fault);
    color: var(--danger-text);
    font-weight: 600;
  }
  button.big {
    min-height: 48px;
    padding: var(--s2) var(--s5);
    font-weight: 600;
  }
  /* This page's emergency stop (the same `estop` as the top bar's): the
     stop's filled red and its press rule (`stop-press.ts`). */
  .stop {
    touch-action: none;
    background: var(--estop);
    border-color: var(--estop);
    color: #fff;
    font-weight: 650;
    padding: var(--s2) var(--s5);
    min-height: 44px;
  }
  @media (forced-colors: active) {
    .stop:not(:disabled) {
      forced-color-adjust: none;
    }
  }
  .stop:disabled {
    background: var(--surface-2);
    border-color: var(--border);
  }
  .zgrid {
    display: grid;
    grid-template-columns: repeat(8, minmax(0, 1fr));
    gap: var(--s2);
  }
  .z {
    min-height: 48px;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
  }
  .facts {
    display: grid;
    gap: var(--s2);
    margin: 0;
  }
  .facts div {
    background: var(--surface-2);
    border-radius: 6px;
    padding: var(--s2) var(--s3);
  }
  dt {
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .mono,
  code {
    font-family: var(--mono);
  }
  .err {
    color: var(--fault);
  }
  .warnings {
    color: var(--warn);
    margin: 0;
  }
  progress {
    width: 100%;
    height: 12px;
    accent-color: var(--accent);
  }
  .muted {
    color: var(--text-3);
    font-size: var(--f-sm);
  }
  @media (max-width: 560px) {
    .zgrid {
      grid-template-columns: repeat(4, minmax(0, 1fr));
    }
    .row > button {
      flex: 1 1 auto;
    }
  }
  @media (pointer: coarse) {
    button {
      min-height: 44px;
    }
  }
</style>
