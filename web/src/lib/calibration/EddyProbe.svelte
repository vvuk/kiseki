<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Eddy-probe calibration (user decision 2026-12-02, ksk-nbu7): start,
  // move the nozzle down to the bed, confirm, home Z. Every step is taken
  // from the daemon's objects.
  import { clock, dash, fmt } from '../monitor/format';
  import { passingWhy } from '../control/controls';
  import AskButton from '../control/AskButton.svelte';
  import { Ask } from '../control/ask.svelte';
  import { homeAsk, LOW_Z, RAISED_Z, sidewaysText } from '../control/homing';
  import EddyTap from './EddyTap.svelte';
  import Steps, { type Done } from './Steps.svelte';
  import { stopText, SWEEP } from './tools';
  import type { EddyCalView } from './eddy.svelte';
  import { Z_DOWN, Z_UP, zLabel, type EddyStep } from './eddy.svelte';

  let { view }: { view: EddyCalView } = $props();

  const TITLES = ['Heat the bed, home X and Y', 'Put the coil over the bed', 'Lower the nozzle to the bed', 'Calibrate', 'Result, then home Z'] as const;
  const daemon = $derived(view.daemon);
  const e = $derived(view.eddy);
  const step = $derived<EddyStep>(view.step);
  const ok = $derived(view.ready);
  const linked = $derived(view.linked);
  const idle = $derived(daemon?.summary === 'idle');
  const m = $derived(view.machine);
  const th = $derived(view.toolhead);
  const xyHomed = $derived(!!m && !!th && th.homed.x && th.homed.y);
  const zOk = $derived(ok && idle);
  const readingAge = $derived(view.readingAge);
  const result = $derived(e?.last_result ?? null);
  const cal = $derived(view.accepted?.calibration ?? result?.calibration ?? null);
  const sweep = $derived(e?.sweep ?? null);
  const zHomed = $derived(!!m && !!th?.homed.z);
  const z = $derived(th?.live_position.z ?? null);
  const low = $derived(!!th?.homed.z && z !== null && z < LOW_Z);
  const pressed = $derived(view.app.onBed.text !== null);
  const HALT = stopText(SWEEP);
  const refused = $derived(step === 'result' && result?.ok === false && !view.accepted);
  // No calibration came out: neither lowering nor calibrating is done.
  const done = $derived<Done[]>([xyHomed ? null : 'open', null, refused ? 'open' : null, refused ? 'failed' : null]);
  // The result says it already.
  const failure = $derived(refused && result && view.failure?.includes(result.message) ? null : view.failure);
  const centreText = $derived(`Move X and Y to the middle of the travel? ${sidewaysText(!!th?.homed.z, z)}`);
  // Asked about exactly this height.
  const ask = new Ask<string>((k, q) => (k === 'centre' ? step === 'start' && view.centreWhy === null && q === centreText : step === 'result' && ok && idle && pressed));
  function centre() {
    if (ask.take('centre')) void view.moveToCentre();
  }
  function homeZ() {
    if (pressed) ask.arm('home', '');
    else void view.home(['z']);
  }
  function homeAnyway() {
    if (ask.take('home')) void view.home(['z']);
  }
  const n = $derived(step === 'start' ? (xyHomed ? 2 : 1) : step === 'lower' ? 3 : step === 'sweeping' ? 4 : 5);
</script>

{#if view.note}<p class="banner note" role="status">{view.note}</p>{/if}
{#if failure}<p class="banner warn" role="status" data-testid="eddy-failure">{failure}</p>{/if}

{#if step === 'none'}
  <p class="muted">
    {#if !daemon}Waiting for the printer's state.{:else if !m}No machine: the printer is {daemon.summary}.{:else}This printer has no eddy probe in its config.{/if}
  </p>
{:else if e}
  {#if e.problem}<p class="banner warn" role="status">Probe: {e.problem}</p>{/if}

  <Steps titles={TITLES} current={n} running={step === 'sweeping'} {done}>
    {#if step === 'start'}
      {#if e.closed}<p class="banner warn" role="status" data-testid="closed">The last session ended without a result: {e.closed}</p>{/if}
      {#if !idle}<p class="muted">The printer is {daemon?.summary}: calibration needs it idle.</p>{/if}
      {#if !xyHomed}
        <p>Heat the bed to the temperature you print at and let it settle: the calibration is best at that temperature. Then home X and Y.</p>
        <div class="row">
          <button class="btn primary big" data-testid="home-xy" disabled={!ok || !idle} title="Home X and Y (turns released motors on)" onclick={() => view.home(['x', 'y'])}>Home X Y</button>
        </div>
      {:else}
        <p>Move the sensor over the bed, then start. The bed is best at the temperature you print at.</p>
        <div class="row">
          <button class="btn primary big" data-testid="start" disabled={!ok || !idle} onclick={() => view.begin()}>Start eddy sensor calibration</button>
          <AskButton {ask} key="centre" text={centreText} onyes={centre} askid="centre-ask" danger={false} class="btn" data-testid="centre" disabled={view.centreWhy !== null} title={view.centreWhy ?? 'Move X and Y to the middle of the travel; Z stays (asks first)'} onclick={() => ask.arm('centre', centreText)}>Move to centre…</AskButton>
          {#if low}<button class="btn" data-testid="raise" disabled={view.raiseWhy !== null} title={view.raiseWhy ?? undefined} onclick={() => view.raise()}>Raise Z to {RAISED_Z} mm</button>{/if}
          {#if view.centreWhy && !passingWhy(view.centreWhy)}<span class="muted" data-testid="centre-why">{view.centreWhy}</span>{/if}
        </div>
        <p class="muted" data-testid="centre-check">Before <b>Move to centre</b>: {sidewaysText(!!th?.homed.z, z)}</p>
      {/if}
    {:else if step === 'lower'}
      <p>Lower the nozzle until a sheet of paper under it just drags, then confirm. Each button moves Z by that many millimetres; nothing stops a move at the bed.</p>
      <div class="zgrid" data-testid="z-up" role="group" aria-label="Z up">
        {#each Z_UP as mm (mm)}
          <button class="btn calib-z" disabled={!zOk} onclick={() => view.moveZ(mm)}>{zLabel(mm)}</button>
        {/each}
      </div>
      <div class="zgrid" data-testid="z-down" role="group" aria-label="Z down">
        {#each Z_DOWN as mm (mm)}
          <button class="btn calib-z" disabled={!zOk} onclick={() => view.moveZ(mm)}>{zLabel(mm)}</button>
        {/each}
      </div>
      <div class="row">
        <button class="btn primary big" data-testid="confirm" disabled={!zOk || view.moving > 0} onclick={() => view.accept()}>Confirm: the nozzle touches the bed</button>
        <button class="btn" data-testid="abort" disabled={!linked} onclick={() => view.abort()}>Abort</button>
      </div>
      <details>
        <summary>Probe reading at the start</summary>
        <p class="muted">The probe sees the bed only near it: a reading that says so was normal while the nozzle was high.</p>
        <p class="mono" data-testid="reading">{e.last_reading?.text ?? dash}{#if readingAge != null} <span class="muted">({clock(readingAge)} ago)</span>{/if}</p>
      </details>
    {:else if step === 'sweeping'}
      {#if sweep}
        <progress max={sweep.total} value={sweep.index} aria-label="Calibration moves"></progress>
        <p class="num" data-testid="sweep">Point {sweep.index} of {sweep.total}, Z {fmt(sweep.z, 3, 'mm')}</p>
      {:else}
        <p class="muted">Starting the calibration moves.</p>
      {/if}
      <div class="row">
        <button class="btn danger big" disabled={view.link !== 'open'} onclick={() => view.stopSweep()} data-testid="eddy-stop">{HALT.label}</button>
      </div>
      <p class="muted" data-testid="eddy-stop-after">{HALT.after}</p>
    {:else}
      <div class="stack" data-testid="result">
        <p><strong>{result?.ok === false && !view.accepted ? 'Not calibrated' : 'Calibrated'}</strong></p>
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
            <ul class="help warn-text">{#each view.accepted.warnings as w, i (i)}<li>{w}</li>{/each}</ul>
          {/if}
          <p>Saved to <code>{view.accepted.file}</code> and in force.</p>
        {/if}
        {#if cal}<p>{zHomed ? 'Z is homed.' : 'Z is not homed after calibrating: home it now with the new calibration.'}</p>{/if}
        <div class="row">
          {#if cal && !zHomed}<AskButton {ask} key="home" text={homeAsk(view.app, ['z'])} onyes={homeAnyway} askid="eddy-ask-home" class={pressed ? 'btn big' : 'btn big primary'} data-testid="home-z" disabled={!ok || !idle || view.app.isBusy('machine.force_move')} onclick={homeZ}>Home Z{pressed ? '…' : ''}</AskButton>{/if}
          <button class="btn" class:primary={!cal || zHomed} class:big={!cal || zHomed} data-testid="done" disabled={!ok} onclick={() => view.done()}>{cal ? 'Done' : 'Start again'}</button>
        </div>
      </div>
    {/if}
  </Steps>
  {#if e.tap && !e.session}<EddyTap {view} eddy={e} tap={e.tap} />{/if}
{/if}

<style>
  .zgrid {
    display: grid;
    grid-template-columns: repeat(8, minmax(0, 1fr));
    gap: var(--s2);
  }
  .calib-z {
    min-height: 48px;
    padding: 0;
    font-weight: 650;
    font-variant-numeric: tabular-nums;
  }
  @media (max-width: 560px) {
    .zgrid {
      grid-template-columns: repeat(4, minmax(0, 1fr));
    }
  }
</style>
