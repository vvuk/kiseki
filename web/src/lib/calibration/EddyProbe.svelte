<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Eddy-probe calibration, step by step (docs/eddy-calibration-daemon-proposal.md
  // section 9). Every step is taken from the daemon's state document.
  import { onDestroy, onMount } from 'svelte';
  import { clock, dash, fmt } from '../monitor/format';
  import { EddyCalView, JOG_COARSE, JOG_FINE, JOG_UP, UP_FIRST, WRONG_NOTE, jogLabel, type EddyStep } from './eddy.svelte';

  let { view = new EddyCalView(), autostart = true }: { view?: EddyCalView; autostart?: boolean } = $props();
  onMount(() => {
    if (autostart) view.start();
  });
  onDestroy(() => {
    if (autostart) view.stop();
  });

  const d = $derived(view.state);
  const e = $derived(view.eddy);
  const step = $derived<EddyStep>(view.step);
  const ok = $derived(view.ready);
  /** Safety controls ("No", Abort): only the link matters. */
  const linked = $derived(view.linked);
  /** Jog buttons also need the daemon to be idle (a session closes on a fault). */
  const jogOk = $derived(ok && d?.summary === 'idle');
  const idle = $derived(d?.summary === 'idle');
  const m = $derived(d?.machine ?? null);
  const xyHomed = $derived(!!m && m.homed[0] && m.homed[1]);
  const ready = $derived(m?.state === 'ready');
  const b = $derived(e?.budget ?? null);
  const left = $derived(b ? Math.max(0, b.max_descent - b.down) : null);
  /** Up jogs left: total up <= 2 x max, net up <= max (JogBudget). */
  const upLeft = $derived(b ? Math.max(0, Math.min(2 * b.max_descent - b.up, b.max_descent - (b.up - b.down))) : null);
  const readingAge = $derived(d && e?.last_reading_t_s != null ? d.t_s - e.last_reading_t_s : null);
  const result = $derived(e?.last_result ?? null);
  const cal = $derived(view.accepted?.calibration ?? result?.calibration ?? null);
  const sweep = $derived(e?.sweep ?? null);

  const order: { id: EddyStep[]; label: string }[] = [
    { id: ['check'], label: 'Check and start' },
    { id: ['direction', 'confirm', 'wrong'], label: 'Direction' },
    { id: ['lower'], label: 'Lower to the paper' },
    { id: ['sweeping'], label: 'Sweep' },
    { id: ['result'], label: 'Result' },
  ];

  function resetBudget() {
    if (
      confirm(
        'Reset the jog budget?\n\nOnly with the nozzle visibly clear of the bed and of the top of the axis: the budget is the last guard against jogging into the bed.',
      )
    )
      void view.resetBudget();
  }
</script>

<div class="head">
  <div class="who">
    <span class="chip {view.link === 'open' ? 'ok' : 'warn'}">{view.link === 'open' ? 'connected' : view.link === 'connecting' ? 'connecting' : `daemon away (attempt ${view.attempt})`}</span>
    {#if d}<span class="chip">{d.summary}</span>{/if}
    {#if m}<span class="chip">{m.state}</span>{/if}
    {#if e?.session}<span class="chip" title="The connection that started the session">session started by client {e.session.started_by}</span>{/if}
  </div>
  <button class="stop" disabled={view.link !== 'open'} data-testid="estop" onclick={() => view.estop()} title="Heaters off, every device halted; the motors stay enabled">
    Emergency stop
  </button>
</div>

<ol class="steps" aria-label="Steps">
  {#each order as o, i (o.label)}
    <li class:current={o.id.includes(step)} aria-current={o.id.includes(step) ? 'step' : undefined}>
      <span class="n">{i + 1}</span>{o.label}
    </li>
  {/each}
</ol>

{#if view.problem}<p class="banner" role="alert">{view.problem}</p>{/if}
{#if view.link === 'reconnecting'}
  <p class="banner warn" role="status">The daemon does not answer. Nothing is sent again when it is back: the page reads the state and you press again.</p>
{/if}
{#if view.note}<p class="banner note" role="status">{view.note}</p>{/if}
{#if view.failure}<p class="banner warn" role="status">{view.failure}</p>{/if}

{#if step === 'none'}
  <p class="muted">
    {#if !d}Waiting for the daemon's state.{:else if !d.machine}No machine: the daemon is {d.summary}.{:else}This printer has no eddy probe in its config.{/if}
  </p>
{:else if e}
  {#if e.problem}<p class="banner warn" role="status">Probe: {e.problem}</p>{/if}

  {#if step === 'check'}
    {#if view.local.wrong !== null}<p class="banner" role="alert" data-testid="wrong-note">{WRONG_NOTE}</p>{/if}
    {#if e.closed}<p class="banner warn" role="status" data-testid="closed">The last session ended without an accept: {e.closed}</p>{/if}
    <section class="card" aria-labelledby="h-check">
      <h3 id="h-check">Check the probe, then start</h3>
      <dl class="facts">
        <div><dt>Probe</dt><dd>{e.name}</dd></div>
        <div>
          <dt>Calibration in force</dt>
          <dd>
            {#if e.calibrated}{e.calibrated.points} points, {fmt(e.calibrated.range_mm[0], 2)} to {fmt(e.calibrated.range_mm[1], 2, 'mm')}, RMS {fmt(e.calibrated.rms_mm, 4, 'mm')}{:else}none: {e.uncalibrated ?? 'not calibrated'}{/if}
          </dd>
        </div>
        <div><dt>Reading</dt><dd class="mono">{e.last_reading?.text ?? dash}{#if readingAge != null} <span class="muted">({clock(readingAge)} ago)</span>{/if}</dd></div>
      </dl>
      {#if view.status}
        <ul class="out">
          {#each view.status.output as o, i (i)}<li><code>{o}</code></li>{/each}
          {#if view.status.reading_error}<li><code class="err">{view.status.reading_error}</code></li>{/if}
        </ul>
      {/if}
      <p>
        Before starting: the carriage is supported or held with the motors enabled, about 20 mm above the bed (measured), and the bed is clear. Start moves
        to the calibration X/Y; Z is not homed afterwards.
      </p>
      {#if !idle}<p class="muted">The daemon is {d?.summary}: calibration needs it idle.</p>{/if}
      <div class="row">
        <button disabled={!ok} onclick={() => view.checkProbe()}>{view.status ? 'Read again' : 'Check the probe'}</button>
        {#if !ready}<button disabled={!ok || !idle} onclick={() => view.enable()}>Enable motors</button>{/if}
        <button disabled={!ok || !idle || !ready} onclick={() => view.home(['x', 'y'])}>{xyHomed ? 'Home X Y again' : 'Home X Y'}</button>
        <button class="primary" disabled={!ok || !idle || !xyHomed} onclick={() => view.begin()}>Start calibration</button>
      </div>
      {#if !xyHomed}<p class="muted">Start needs X and Y homed.</p>{/if}
      {#if b}
        <div class="row secondary">
          <span class="num grow-text">Jogged since Z was homed: down {fmt(b.down, 2)} of {fmt(b.max_descent, 2, 'mm')}, up {fmt(b.up, 2, 'mm')}.</span>
          <button disabled={!ok} onclick={resetBudget}>Reset jog budget…</button>
        </div>
      {/if}
    </section>
  {:else if step === 'direction' || step === 'confirm' || step === 'wrong' || step === 'lower'}
    <section class="card" aria-labelledby="h-jog">
      {#if step === 'direction'}
        <h3 id="h-jog">First jog: up, to check the direction</h3>
        <p>Watch the nozzle. This jog must move it <b>up</b>.</p>
        <div class="jogs">
          <button class="jog up" data-testid="jog-up-first" disabled={!jogOk} onclick={() => view.jog(UP_FIRST)}>{jogLabel(UP_FIRST)}</button>
        </div>
      {:else if step === 'confirm'}
        <h3 id="h-jog">Did Z go up on the Up jog?</h3>
        <p>
          Down jogs stay locked until this page has your answer for this session. If you did not see the Up jog (the page was reloaded or lost its
          connection, or someone else sent it), send another Up 1 mm and watch the nozzle.
        </p>
        <div class="row">
          <button class="primary big" data-testid="yes" disabled={!ok} onclick={() => view.wentUp()}>Yes, it went up</button>
          <button class="danger big" data-testid="no" disabled={!linked} onclick={() => view.wentDown()}>No, it went down</button>
          <button class="jog up" data-testid="jog-up-again" disabled={!jogOk} onclick={() => view.jog(UP_FIRST)}>Send another {jogLabel(UP_FIRST)}</button>
        </div>
        <p class="muted">"No" ends the session (no emergency stop: the jog has finished). Support the carriage if the motors may release.</p>
      {:else if step === 'wrong'}
        <h3 id="h-jog">The Z direction is wrong</h3>
        <p class="banner" role="alert" data-testid="wrong-note">{WRONG_NOTE}</p>
        <p>The session is being ended. Down jogs stay locked. If ending it fails, press Abort session again.</p>
      {:else}
        <h3 id="h-jog">Lower the nozzle onto the paper</h3>
        <p class="warn-text" role="note">
          Each jog goes down by what you click; nothing stops it at the bed. Use large steps only while the gap is clearly larger, then 0.1 and 0.02 mm with
          a sheet of paper until it just drags.
        </p>
        <div class="jogs-wrap" data-testid="jogs">
          <div class="jogs" data-testid="jogs-up">
            {#each JOG_UP as mm (mm)}
              <button class="jog up" disabled={!jogOk} onclick={() => view.jog(mm)}>{jogLabel(mm)}</button>
            {/each}
          </div>
          <div class="jogs coarse" data-testid="jogs-coarse" role="group" aria-label="Coarse steps down">
            {#each JOG_COARSE as mm (mm)}
              <button class="jog down" disabled={!jogOk} onclick={() => view.jog(mm)}>{jogLabel(mm)}</button>
            {/each}
          </div>
          <div class="jogs fine" data-testid="jogs-fine" role="group" aria-label="Fine steps down">
            {#each JOG_FINE as mm (mm)}
              <button class="jog down" disabled={!jogOk} onclick={() => view.jog(mm)}>{jogLabel(mm)}</button>
            {/each}
          </div>
        </div>
      {/if}

      {#if b}
        <div class="budget" data-testid="budget">
          <div class="bar"><meter min="0" max={b.max_descent} value={b.down} aria-label="Descent used"></meter></div>
          <p class="num">Down {fmt(b.down, 2)} of {fmt(b.max_descent, 2, 'mm')} used, <b>{fmt(left, 2, 'mm')} left</b>; up {fmt(b.up, 2, 'mm')} so far, <b>{fmt(upLeft, 2, 'mm')} up left</b>.</p>
        </div>
      {/if}
      <dl class="facts">
        <div>
          <dt>Reading after the last jog</dt>
          <dd class="mono" data-testid="reading">{e.last_reading?.text ?? dash}{#if readingAge != null} <span class="muted">({clock(readingAge)} ago)</span>{/if}</dd>
        </div>
        {#if e.last_reading}
          <div class="small">
            <dt>Frequency, spread, errors</dt>
            <dd class="num">{fmt(e.last_reading.freq_hz, 1, 'Hz')}, ± {fmt(e.last_reading.std_hz, 1, 'Hz')}, {e.last_reading.errors} errors of {e.last_reading.samples}</dd>
          </div>
        {/if}
      </dl>
      {#if step === 'lower'}
        <div class="row">
          <button class="primary big" disabled={!jogOk} onclick={() => view.accept()}>The paper just drags: accept</button>
        </div>
      {/if}
      <div class="row secondary">
        <button data-testid="abort" disabled={!linked} onclick={() => view.abort()}>Abort session</button>
        <button disabled={!ok} onclick={resetBudget}>Reset jog budget…</button>
      </div>
    </section>
  {:else if step === 'sweeping'}
    <section class="card" aria-labelledby="h-sweep">
      <h3 id="h-sweep">Sweeping</h3>
      {#if sweep}
        <progress max={sweep.total} value={sweep.index}></progress>
        <p class="num" data-testid="sweep">Point {sweep.index} of {sweep.total}, Z {fmt(sweep.z, 3, 'mm')}</p>
      {:else}
        <p class="muted">Starting the sweep.</p>
      {/if}
      <div class="row">
        <button class="danger" disabled={view.link !== 'open'} onclick={() => view.stopSweep()}>Stop the sweep</button>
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
        {#each view.accepted.output as o, i (i)}<p class="muted"><code>{o}</code></p>{/each}
      {/if}
      <p class="muted" data-testid="result-age">
        {#if view.resultAt !== null && d}Produced {clock(d.t_s - view.resultAt)} ago (seen by this page when it appeared).{:else}Produced earlier: the daemon's state carries no time for it, and this page opened after it. It may be old.{/if}
      </p>
      {#if e.closed && result?.ok !== false}<p class="banner warn" role="status">{e.closed}</p>{/if}
      <div class="row">
        {#if cal}<button class="primary big" disabled={!ok || !idle} onclick={() => view.home(['z'])}>Home Z</button>{/if}
        <button disabled={!ok} onclick={() => view.done()}>Done</button>
      </div>
      {#if cal}<p class="muted">Z is not homed after the sweep: home it now with the new calibration.</p>{/if}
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
  .steps {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    list-style: none;
    padding: 0;
    margin: 0 0 var(--s4);
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .steps li {
    display: flex;
    align-items: center;
    gap: var(--s1);
    padding: 2px var(--s2) 2px 2px;
    border-radius: 999px;
  }
  .steps .n {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    border: 1px solid var(--border);
  }
  .steps li.current {
    color: var(--text);
    background: var(--surface-2);
    font-weight: 600;
  }
  .steps li.current .n {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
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
  .grow-text {
    flex: 1 1 240px;
    font-size: var(--f-sm);
    color: var(--text-2);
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
    color: #fff;
  }
  button.danger:not(:disabled) {
    background: var(--fault);
    border-color: var(--fault);
    color: #fff;
  }
  button.big {
    min-height: 48px;
    padding: var(--s2) var(--s5);
    font-weight: 600;
  }
  .stop {
    background: var(--fault);
    border-color: var(--fault);
    color: #fff;
    font-weight: 650;
    padding: var(--s2) var(--s5);
    min-height: 44px;
  }
  .stop:disabled {
    background: var(--surface-2);
    border-color: var(--border);
  }
  .jogs {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(130px, 1fr));
    gap: var(--s2);
  }
  .jogs-wrap {
    display: flex;
    flex-direction: column;
    gap: var(--s5);
  }
  .jogs.coarse {
    gap: var(--s5);
  }
  .jog {
    min-height: 64px;
    font-size: var(--f-lg);
    font-weight: 650;
  }
  .jog.down:not(:disabled) {
    border: 2px solid var(--warn);
    background: color-mix(in srgb, var(--warn) 12%, var(--surface));
  }
  .jog.up:not(:disabled) {
    border: 2px solid var(--ok);
    background: color-mix(in srgb, var(--ok) 12%, var(--surface));
  }
  .warn-text {
    color: var(--warn);
    font-weight: 600;
  }
  .budget .bar meter {
    width: 100%;
    height: 12px;
  }
  .budget p {
    font-size: var(--f-sm);
    color: var(--text-2);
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
  .out {
    list-style: none;
    padding: 0;
    margin: 0;
    font-size: var(--f-sm);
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
    .jogs {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
    .row > button {
      flex: 1 1 auto;
    }
  }
</style>
