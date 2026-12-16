<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Resonance measurement:
  // check, measure X or Y, the result with its plot and candidates, the
  // config text and "apply now". The daemon owns the measurement and its
  // numbers; this page shows them.
  import { onDestroy, onMount } from 'svelte';
  import { useApp } from '../shell/app.svelte';
  import { fmt } from '../monitor/format';
  import type { ResonanceResult } from '../api/types';
  import ResonancePlot from './ResonancePlot.svelte';
  import { hasMissing, plotModel } from './resonance-plot';
  import { AXES, CHECK_TTL_MS, ResonanceView, lastView, pctText, type Axis } from './resonance.svelte';
  import { stopPress } from '../shell/stop-press';

  let { view = new ResonanceView(useApp()), autostart = true }: { view?: ResonanceView; autostart?: boolean } = $props();
  onMount(() => {
    if (autostart) view.start();
  });
  onDestroy(() => {
    if (autostart) view.stop();
  });

  const d = $derived(view.state);
  const m = $derived(d?.machine ?? null);
  const blocked = $derived(view.blocked);
  const blockedMeasure = $derived(view.blockedMeasure);
  const free = $derived(view.pending === null);
  const running = $derived(view.running || view.measuring !== null);
  const U = (a: Axis) => a.toUpperCase();
  const homed = (a: Axis) => !!m?.homed[a === 'x' ? 0 : 1];
  const hex = (n: number) => `0x${n.toString(16).padStart(2, '0')}`;

  // The message belongs to the text it was said about.
  let copied = $state<Record<string, { text: string; said: string }>>({});
  async function copy(a: Axis, text: string, area: HTMLTextAreaElement | undefined): Promise<void> {
    let ok: boolean;
    try {
      if (!navigator.clipboard) throw new Error('no clipboard');
      await navigator.clipboard.writeText(text);
      ok = true;
    } catch {
      // Not a secure context (plain http on the LAN): select it and copy.
      area?.focus();
      area?.select();
      ok = !!area && typeof document.execCommand === 'function' && document.execCommand('copy');
    }
    copied = { ...copied, [a]: { text, said: ok ? 'Copied.' : 'Not copied: the text is selected, press Ctrl+C to copy.' } };
  }
  const areas: Record<string, HTMLTextAreaElement | undefined> = $state({});

  /** The plot is rebuilt only for a new result. */
  const models = $derived.by(() => {
    const out: Partial<Record<Axis, ReturnType<typeof plotModel>>> = {};
    for (const a of AXES) {
      const v = lastView(view.last?.[a]);
      const r = v.kind === 'result' ? v.result : v.kind === 'failed' ? v.older : null;
      if (r) out[a] = plotModel(r);
    }
    return out;
  });
  const damping = (r: ResonanceResult, i: number) => {
    const md = r.modes[i];
    return md.damping_unresolved ? 'at most 0.02' : fmt(md.damping, 3);
  };
</script>

{#snippet differ(a: Axis)}
  <div class="banner" role="alert" data-testid={`differs-${a}`}>
    <p><strong>The daemon's figures for this measurement of {U(a)} are not the ones announced before it:</strong></p>
    {#each view.differs[a] ?? [] as l (l)}<p>{l}</p>{/each}
  </div>
{/snippet}

<div class="head">
  <div class="who">
    <span class="chip {view.link === 'open' ? 'ok' : 'warn'}">{view.link === 'open' ? 'connected' : view.link === 'connecting' ? 'connecting' : `daemon away (attempt ${view.attempt})`}</span>
    {#if d}<span class="chip">{d.summary}</span>{/if}
    {#if m}<span class="chip">{m.state}</span>{/if}
    {#if !view.live}<span class="chip warn" role="status" title={view.staleWhy ?? ''}>values not live</span>{/if}
  </div>
  <button class="stop" disabled={view.link !== 'open'} data-testid="estop" use:stopPress={() => view.estop()} title="Heaters off, every device halted at once; the machine faults (recover afterwards)">
    Emergency stop
  </button>
</div>

{#if view.problem}<p class="banner" role="alert">{view.problem}</p>{/if}
{#if view.link === 'reconnecting'}
  <p class="banner warn" role="status" data-testid="away">
    The daemon does not answer. A measurement belongs to the daemon and is not stopped by a lost connection: when the daemon is back the page reads the state again. Nothing is sent again.
  </p>
{/if}
{#if view.note}<p class="banner note" role="status">{view.note}</p>{/if}
{#if view.failure}<p class="banner warn" role="status">{view.failure}</p>{/if}

<p class="intro">
  With an accelerometer on the toolhead the daemon shakes one axis through a range of frequencies for about a minute, listens to the sensor and suggests an <code>input-shaper</code> line. Home the axis you measure, move the toolhead to the middle and raise Z well clear of the bed: only the measured axis has to be homed, and nothing checks Z for you.
</p>

{#if running}
  <section class="card running" aria-labelledby="h-run" data-testid="running">
    <h3 id="h-run">Measuring{view.measuring ? ` ${U(view.measuring)}` : ''}</h3>
    {#if view.measuring === null}<p class="muted">A measurement is running{view.link === 'open' ? '' : ' (as last seen: the daemon does not answer)'}.</p>{/if}
    {#each AXES as a (a)}
      {#if view.measuring === a && view.differs[a]}{@render differ(a)}{/if}
    {/each}
    <p>The axis shakes and buzzes, rising in pitch. Closing or reloading this page does not stop it.</p>
    {#if view.progress.length}
      <p class="mono now" data-testid="progress" aria-live="polite">{view.progress.at(-1)}</p>
      {#if view.progress.length > 1}
        <ol class="lines mono">{#each view.progress.slice(0, -1) as l, i (i)}<li>{l}</li>{/each}</ol>
      {/if}
    {:else}
      <p class="muted">Progress appears with the daemon's next line (one per 10 Hz of the sweep).</p>
    {/if}
    <div class="row">
      <button class="danger" data-testid="abort" disabled={view.link !== 'open' || !view.running} onclick={() => view.abort()}>Stop the measurement</button>
    </div>
    <ul class="help">
      <li><strong>Stop the measurement</strong> (<code>machine.abort</code>): the shaking stops within about a second. There is no result. The toolhead stays where the stop leaves it, up to about 5 mm from the start on the default range (the message says how far); the motors stay homed and there is no fault.</li>
      <li><strong>Emergency stop</strong> (top right): every device halts at once and the heaters turn off. The machine faults: recover it afterwards.</li>
    </ul>
  </section>
{/if}

{#if blocked && !running}<p class="banner note" role="status" data-testid="blocked">{blocked}</p>{:else if blockedMeasure && !running}<p class="banner note" role="status" data-testid="blocked">{blockedMeasure}</p>{/if}

<section class="card" aria-labelledby="h-sweep">
  <h3 id="h-sweep">Check, then measure</h3>
  <div class="form">
    <!-- Text inputs: a number input rewrites or hides what it cannot read. -->
    <label>From <span class="unit">Hz</span><input type="text" inputmode="decimal" autocomplete="off" data-testid="from" placeholder={view.band ? `config: ${view.band[0]}` : "config's"} bind:value={view.input.from} /></label>
    <label>To <span class="unit">Hz</span><input type="text" inputmode="decimal" autocomplete="off" data-testid="to" placeholder={view.band ? `config: ${view.band[1]}` : "config's"} bind:value={view.input.to} /></label>
    <label>Acceleration <span class="unit">mm/s²</span><input type="text" inputmode="decimal" autocomplete="off" data-testid="accel" placeholder={view.cap ? `config: ${view.cap}` : "config's"} bind:value={view.input.maxAccel} /></label>
  </div>
  <p class="muted" data-testid="cap">
    An empty field takes the config's <code>resonance-test</code> value. Use digits and a decimal point. Here the range can only be narrowed and the acceleration only lowered; keep the expected resonance inside the range.
    {#if view.cap !== null}The config's acceleration cap is <strong>{view.cap} mm/s²</strong>{#if view.band}, its range {view.band[0]} to {view.band[1]} Hz{/if}.{:else}The config's cap and range show after a check with these fields empty.{/if}
  </p>
  <div class="axes">
    {#each AXES as a (a)}
      {@const p = view.params(a)}
      {@const c = view.checks[a]}
      {@const ok = view.passedCheck(a)}
      <div class="axis" data-testid={`axis-${a}`}>
        <h4>{U(a)}</h4>
        {#if typeof p === 'string'}<p class="err" role="status">{p}</p>{/if}
        {#if m && !homed(a)}<p class="muted">{U(a)} is not homed.</p>{/if}
        <div class="row">
          <button data-testid={`check-${a}`} disabled={!free || blockedMeasure !== null || typeof p === 'string'} onclick={() => view.check(a)}>Check {U(a)}</button>
        </div>
        {#if c?.result}
          <dl class="facts" data-testid={`check-result-${a}`}>
            <div><dt>Can start now</dt><dd>yes (nothing moved)</dd></div>
            <div><dt>Sensor</dt><dd>accelerometer <code>{c.result.accel}</code> on <code>{c.result.device}</code> at {c.result.sample_rate} Hz {#if c.result.chip_id != null}(answered, chip id {hex(c.result.chip_id)}){/if}</dd></div>
            <div><dt>Sweep</dt><dd class="num">{c.result.band[0]} to {c.result.band[1]} Hz in {fmt(c.result.duration_s, 1, 's')}</dd></div>
            <div><dt>Acceleration</dt><dd class="num">up to {c.result.max_accel} mm/s²</dd></div>
            <div><dt>Travel</dt><dd class="num">{fmt(c.result.travel[0], 2)} to {c.result.travel[1] >= 0 ? '+' : ''}{fmt(c.result.travel[1], 2)} mm from {fmt(c.result.start, 2)} (a stop at any moment included)</dd></div>
            <div><dt>Peak speed</dt><dd class="num">{fmt(c.result.peak_velocity, 1, 'mm/s')} (a stop at any moment included)</dd></div>
            <div><dt>Segments</dt><dd class="num">{fmt(c.result.segment_rate, 0)} of {fmt(c.result.segment_capacity, 0)} per second; smallest lobe {fmt(c.result.min_lobe_usteps, 2)} microsteps</dd></div>
          </dl>
        {:else if c?.error}
          <div class="banner warn" role="status" data-testid={`check-error-${a}`}>
            <p>Refused: {c.error}</p>
            {#if /no accelerometer/.test(c.error)}
              <p>The printer config must declare an accelerometer, on a board whose firmware reads it, and name it in <code>resonance-test</code>: see the user guide, "Running Kiseki", section "Measuring resonances".</p>
            {/if}
          </div>
        {/if}
        {#if ok}
          <p class="warn-text" data-testid={`measure-note-${a}`}>
            Measuring {U(a)} shakes the printer for about {fmt(ok.duration_s, 0)} s at up to {ok.max_accel} mm/s², within the travel above; the toolhead ends where it began.
          </p>
          <p class="muted">A check is a snapshot: it is dropped after {CHECK_TTL_MS / 1000} s, or sooner when the page sees the machine change. Measure sends this range and acceleration.</p>
        {:else}
          {#if view.dropped[a]}<p class="warn-text" role="status" data-testid={`dropped-${a}`}>The check of {U(a)} was discarded: {view.dropped[a]}. Check again.</p>{/if}
          <p class="muted">Measure is offered after a check of {U(a)} with these values has passed.</p>
        {/if}
        <div class="row">
          <button class="primary big" data-testid={`measure-${a}`} disabled={!free || !ok || blockedMeasure !== null} onclick={() => view.measure(a)}>Measure {U(a)}</button>
        </div>
      </div>
    {/each}
  </div>
</section>

{#each AXES as a (a)}
  {@const v = lastView(view.last?.[a])}
  {@const ap = view.applied[a]}
  <section class="card" aria-labelledby={`h-res-${a}`} data-testid={`result-${a}`}>
    <h3 id={`h-res-${a}`}>{U(a)}: result</h3>
    {#if view.differs[a]}{@render differ(a)}{/if}
    {#if view.measureError[a] && !(v.kind === 'failed' && v.error === view.measureError[a])}<p class="banner warn" role="status" data-testid={`measure-error-${a}`}>Measure {U(a)}: {view.measureError[a]}</p>{/if}
    {#if v.kind === 'unknown'}
      <p class="muted">Reading the results.</p>
    {:else if v.kind === 'none'}
      <p class="muted" data-testid={`none-${a}`}>No measurement of {U(a)} since the daemon started.</p>
    {:else if v.kind === 'cleared'}
      <p data-testid={`cleared-${a}`}>The measurement of {U(a)} was cleared by a config reload or reconnect: a result belongs to the machine it was measured on. Measure again.</p>
    {:else}
      {#if v.kind === 'failed'}
        <div class="banner warn" role="status" data-testid={`failed-${a}`}>
          <p>{U(a)}: the latest run gave no result: {v.error}</p>
        </div>
      {/if}
      {@const r = v.kind === 'result' ? v.result : v.older}
      {@const old = v.kind === 'failed'}
      {#if r}
      {@const model = models[a]}
      {#if old}
        <h4 data-testid={`older-${a}`}>{U(a)}: measured at {fmt(r.t_s, 0)} s</h4>
        <p class="muted">From an earlier run, not the latest one. It cannot be applied (the daemon applies the latest run only); its config text can still be copied.</p>
      {/if}
      <p class="muted">{#if !old}Measured at {fmt(r.t_s, 0)} s (seconds since the daemon started){/if}{old ? 'Ran' : ', ran'} {fmt(r.check.band[0], 0)} to {fmt(r.check.band[1], 0)} Hz at up to {fmt(r.check.max_accel, 0)} mm/s².</p>
      {#if hasMissing(r)}<p class="banner warn" role="status" data-testid={`missing-${a}`}>Some values in the daemon's result are not numbers: they show as – and their points are left out of the plot.</p>{/if}
      {#if r.unresolved}
        <p class="banner warn" role="status" data-testid={`unresolved-${a}`}>The resonances are poorly resolved: the remaining vibration is not known; check with a test print.</p>
      {:else if r.flagged}
        <p class="banner warn" role="status" data-testid={`flagged-${a}`}>No shaper reaches the 10 % target: the one with the least worst case is suggested. It is the best available, not a good one.</p>
      {/if}
      <ul class="modes" data-testid={`modes-${a}`}>
        {#each r.modes as md, i (i)}
          <li>Resonance <strong class="num">{fmt(md.frequency, 1)} Hz</strong>, damping <span class="num">{damping(r, i)}</span>, peak gain <span class="num">{fmt(md.peak_gain, 1)}</span> {#if md.poorly_resolved}<em>(poorly resolved)</em>{/if}</li>
        {/each}
      </ul>
      {#if model}<ResonancePlot {model} label={`Frequency response of ${U(a)}: measured and after each shaper, ${r.check.band[0]} to ${r.check.band[1]} Hz`} />{/if}
      <div class="scroll">
        <table data-testid={`candidates-${a}`}>
          <caption>Shapers, predicted from the fitted resonances</caption>
          <thead>
            <tr><th scope="col">Shaper</th><th scope="col">Hz</th><th scope="col">Damping</th><th scope="col">Remaining</th><th scope="col">Worst ±{fmt(r.tolerance * 100, 0)} %</th><th scope="col">10 % target</th><th scope="col">Length</th><th scope="col">Corner</th>{#if !old}<th scope="col"><span class="sr">Apply</span></th>{/if}</tr>
          </thead>
          <tbody>
            {#each r.candidates as c, i (c.shaper)}
              <tr class:suggested={i === r.suggested}>
                <th scope="row">{c.shaper} {#if i === r.suggested}<span class="tag">← suggested</span>{/if}</th>
                <td class="num">{fmt(c.frequency, 1)}</td>
                <td class="num">{fmt(c.damping, 2)}</td>
                <td class="num">{r.unresolved ? 'not known' : pctText(c.remaining)}</td>
                <td class="num">{r.unresolved ? 'not known' : pctText(c.worst)}</td>
                <td>{r.unresolved ? 'not known' : c.passes ? '✓ meets' : '✗ above'}</td>
                <td class="num">{fmt(c.length_ms, 1)} ms</td>
                <td class="num">{fmt(c.corner_cut_mm, 3)} mm</td>
                {#if !old}
                  <td>
                    {#if !r.unresolved}
                      <button data-testid={`apply-${a}-${c.shaper}`} disabled={!free || blocked !== null} aria-label={`Apply ${c.shaper} to ${U(a)} now`} onclick={() => view.apply(a, c.shaper)}>Apply now</button>
                    {/if}
                  </td>
                {/if}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <ul class="help">
        <li><strong>Remaining</strong>: the predicted ringing left after a corner, compared with no shaper. <strong>Worst</strong>: the same if the real frequency is up to {fmt(r.tolerance * 100, 0)} % off. <strong>Suggested</strong>: the shortest shaper whose remaining and worst are both 10 % or less. Length and corner: how long the shaper is and how much it rounds a corner; shorter is better.</li>
        <li data-testid="floor">The predicted remaining vibration is for the commanded motion; it does not include a floor from step granularity. On the simulated plant that floor was about 27 % of a small move's ringing at 16 microsteps (7 % at 64, 2 % at 256), and no shaper removes it. Whether real motors show it is not known.</li>
      </ul>
      <p class="muted num">{r.samples} samples, {r.lost} lost, {r.overflows} FIFO overflows, alignment within {fmt(r.alignment_ms, 1)} ms, scale {fmt(r.scale, 2)}</p>
      <div class="config">
        <label for={`cfg-${a}`}>Config text</label>
        <textarea id={`cfg-${a}`} readonly rows="3" data-testid={`config-${a}`} bind:this={areas[a]}>{r.config_text}</textarea>
        <div class="row">
          <button data-testid={`copy-${a}`} onclick={() => copy(a, r.config_text, areas[a])}>Copy</button>
          {#if copied[a]?.text === r.config_text}<span class="muted" role="status" data-testid={`copied-${a}`}>{copied[a].said}</span>{/if}
        </div>
        <p class="muted">Paste the <code>input-shaper</code> line into the <code>axis "{a}"</code> block of your printer config to keep it. Kiseki never writes the config: nothing is saved until you paste it there.</p>
      </div>
      {#if old}
        <p class="muted" data-testid={`no-apply-${a}`}>Apply is not offered for an earlier run: measure again.</p>
      {:else if r.unresolved}
        <p class="muted" data-testid={`no-apply-${a}`}>Apply is not offered: the resonances were poorly resolved, so no figure backs a shaper. Judge the config line above and paste it by hand if you want it.</p>
      {:else}
        <p class="muted">Apply now sets that shaper in the running daemon until it restarts, the config is reloaded or the session reconnects; it is refused during a print and never changes the config file.</p>
      {/if}
      {/if}
    {/if}
    {#if ap?.ok}
      <div class="banner note" role="status" data-testid={`applied-${a}`}>
        {#each ap.ok.output as l, i (i)}<p>{l}</p>{/each}
      </div>
    {:else if ap?.error}
      <p class="banner warn" role="status" data-testid={`apply-error-${a}`}>Apply refused: {ap.error}</p>
    {/if}
  </section>
{/each}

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
  .card .banner {
    margin: 0;
  }
  .banner p + p {
    margin-top: var(--s2);
  }
  .intro {
    margin: 0 0 var(--s4);
    max-width: 760px;
    color: var(--text-2);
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
    margin-bottom: var(--s4);
  }
  .card.running {
    border-color: var(--accent);
  }
  h3 {
    margin: 0;
    font-size: var(--f-lg);
  }
  h4 {
    margin: 0;
    font-size: var(--f-md);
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
  .form {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
  }
  .form label {
    display: flex;
    flex-direction: column;
    gap: var(--s1);
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .unit {
    color: var(--text-3);
  }
  input,
  textarea {
    font: inherit;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s2);
  }
  input {
    width: 9em;
    font-variant-numeric: tabular-nums;
  }
  textarea {
    width: 100%;
    font-family: var(--mono);
    font-size: var(--f-sm);
    resize: vertical;
    box-sizing: border-box;
  }
  .axes {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
    gap: var(--s4);
  }
  .axis {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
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
  button:focus-visible,
  input:focus-visible,
  textarea:focus-visible {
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
  .facts {
    display: grid;
    gap: var(--s1);
    margin: 0;
  }
  .facts div {
    background: var(--surface-2);
    border-radius: 6px;
    padding: var(--s1) var(--s3);
  }
  dt {
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  .num {
    font-variant-numeric: tabular-nums;
  }
  .mono,
  code {
    font-family: var(--mono);
  }
  .now {
    font-size: var(--f-lg);
  }
  .lines {
    margin: 0;
    padding-left: var(--s5);
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .help {
    margin: 0;
    padding-left: var(--s5);
    color: var(--text-2);
    font-size: var(--f-sm);
    display: flex;
    flex-direction: column;
    gap: var(--s1);
  }
  .modes {
    margin: 0;
    padding-left: var(--s5);
  }
  .err {
    color: var(--fault);
  }
  .warn-text {
    color: var(--warn);
  }
  .scroll {
    overflow-x: auto;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    font-size: var(--f-sm);
  }
  caption {
    text-align: left;
    color: var(--text-2);
    padding-bottom: var(--s1);
  }
  th,
  td {
    text-align: left;
    padding: var(--s1) var(--s2);
    border-bottom: 1px solid var(--grid);
    white-space: nowrap;
  }
  td.num {
    text-align: right;
  }
  tr.suggested {
    background: var(--surface-2);
    font-weight: 600;
  }
  .tag {
    color: var(--accent);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  .config {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .config label {
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .muted {
    color: var(--text-3);
    font-size: var(--f-sm);
  }
  @media (max-width: 560px) {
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
