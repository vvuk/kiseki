<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The input shaper of one axis at a time: home, check, measure, the
  // result with its plot and the suggested shaper. The daemon owns the
  // measurement and its numbers; this page shows them.
  import { fmt } from '../monitor/format';
  import type { ResonanceResult, ResonanceCandidate } from '../api/types';
  import AskLine from '../control/AskLine.svelte';
  import { Ask } from '../control/ask.svelte';
  import { LOW_Z, RAISED_Z, sidewaysText } from '../control/homing';
  import ConfigText from './ConfigText.svelte';
  import ResonancePlot from './ResonancePlot.svelte';
  import { hasMissing, plotModel, responseModel } from './resonance-plot';
  import { AXES, CHECK_TTL_MS, GLIDE_MM, SWEEP_HZ, lastView, leftText, oneLeft, type Axis, type ResonanceView } from './resonance-view.svelte';
  import Steps, { type Done } from './Steps.svelte';

  let { view }: { view: ResonanceView } = $props();
  const uid = $props.id();

  const d = $derived(view.state);
  const m = $derived(d?.machine ?? null);
  const blocked = $derived(view.blocked);
  const blockedMeasure = $derived(view.blockedMeasure);
  const free = $derived(view.pending === null);
  const running = $derived(view.running || view.measuring !== null);
  const U = (x: Axis) => x.toUpperCase();
  const homed = (x: Axis) => !!m?.homed[x === 'x' ? 0 : 1];
  const hex = (n: number) => `0x${n.toString(16).padStart(2, '0')}`;

  // The axis shown: the one measured when the tool opens, else the first
  // the config can measure; from then on only the user switches.
  let chosen = $state<Axis | null>(null);
  const a = $derived<Axis>(chosen ?? view.runAxis ?? AXES.find((x) => view.unavailableWhy(x) === null) ?? 'x');
  $effect(() => {
    if (chosen === null && d) chosen = a;
  });

  // "Measure again": back to the check until a run has ended.
  let again = $state<Record<Axis, boolean>>({ x: false, y: false });
  let ran = false;
  $effect(() => {
    if (ran && !running) again = { x: false, y: false };
    ran = running;
  });

  const p = $derived(view.params(a));
  // The range and acceleration fields: the user's to fold, opened when a
  // value in them is wrong.
  let rangeOpen = $state(false);
  $effect(() => {
    if (typeof p === 'string') rangeOpen = true;
  });
  const c = $derived(view.checks[a]);
  const ok = $derived(view.passedCheck(a));
  const v = $derived(lastView(view.last?.[a]));
  /** The latest run failed because of friction: its message gives the next command. */
  const stuck = $derived(v.kind === 'failed' && /too weak to overcome friction|friction bends the response/.test(v.error));
  const ap = $derived(view.applied[a]);
  /** The run shown is the selected axis's (or the daemon does not say whose). */
  const runHere = $derived(running && (view.runAxis ?? a) === a);
  const step = $derived(runHere ? 3 : (v.kind === 'result' || v.kind === 'failed') && !again[a] ? 4 : !homed(a) || !m ? 1 : ok ? 3 : 2);
  const titles = $derived([`Home ${U(a)}`, 'Get ready and check', `Measure ${U(a)}`, `Result for ${U(a)}`]);

  const r = $derived(v.kind === 'result' ? v.result : v.kind === 'failed' ? v.older : null);
  /** The result is not the latest run's: nothing is suggested from it, its
   *  shapers can still be picked in the table. */
  const old = $derived(v.kind === 'failed');
  const best = $derived<ResonanceCandidate | null>(r?.candidates[r.suggested] ?? null);
  /** The plot is rebuilt only for a new result. */
  const model = $derived(r ? plotModel(r) : null);
  /** What the latest run measured when it gave no result. */
  const response = $derived(v.kind === 'failed' ? v.response : null);
  const responsePlot = $derived(response ? responseModel(response) : null);
  const samples = $derived(view.last?.[a].samples ?? 0);
  const inForce = $derived(d?.shaper[a] ?? null);

  const measureWhy = $derived(!free ? 'A request is in flight' : (blockedMeasure ?? view.unavailableWhy(a)));
  const measureText = $derived(
    ok ? `Measure ${U(a)} now? It shakes the printer along ${U(a)} for about ${fmt(ok.duration_s, 0, 's')}, from ${ok.band[0]} to ${ok.band[1]} Hz at up to ${ok.max_accel} mm/s².` : '',
  );
  const middleWhy = $derived(view.moveWhy ?? (view.live ? null : 'The values are not live'));
  const middleText = $derived(`Move ${m?.homed[0] && m.homed[1] ? 'X and Y' : m?.homed[0] ? 'X' : 'Y'} to the middle of the travel? ${sidewaysText(!!m?.homed[2], view.z)}`);
  // Asked about exactly this check, and exactly this height.
  const ask = new Ask<string>((k, t) => (k === 'measure' ? step === 3 && measureWhy === null && ok !== null && t === measureText : step === 2 && middleWhy === null && view.toMiddle !== null && t === middleText));
  function measure() {
    if (measureWhy === null && ask.take('measure')) void view.measure(a);
  }
  function middle() {
    if (middleWhy === null && ask.take('middle')) void view.moveToMiddle();
  }
  const done = $derived<Done[]>([m && homed(a) ? null : 'open', step === 3 && !running ? 'can start now' : null, v.kind === 'failed' ? 'failed' : null]);

  function stateOf(x: Axis): string {
    if (running && view.runAxis === x) return 'measuring';
    if (view.unavailableWhy(x)) return 'cannot be measured';
    const l = lastView(view.last?.[x]);
    if (view.applied[x]?.ok) return 'applied';
    if (l.kind === 'result') return 'measured';
    if (l.kind === 'failed') return 'no result';
    return m && !homed(x) ? 'not homed' : 'not measured';
  }
  const damping = (md: ResonanceResult['modes'][number]) => (md.damping_unresolved ? 'at most 0.02' : fmt(md.damping, 3));
  const left = (r: ResonanceResult, x: ResonanceCandidate) => r.warning && !r.unresolved ? `${oneLeft(r, x)} of the ringing left` : `${leftText(r, x.remaining, true)} of the ringing left, ${leftText(r, x.worst)} at worst`;
</script>

{#snippet differ()}
  {#if view.differs[a]}
    <div class="banner" role="alert" data-testid={`differs-${a}`}>
      <p><strong>The daemon's figures for this measurement of {U(a)} are not the ones announced before it:</strong></p>
      {#each view.differs[a] ?? [] as l (l)}<p>{l}</p>{/each}
    </div>
  {/if}
{/snippet}

{#if view.note}<p class="banner note" role="status">{view.note}</p>{/if}
{#if view.failure}<p class="banner warn" role="status">{view.failure}</p>{/if}

<div class="row" role="group" aria-label="Axis">
  {#each AXES as x (x)}
    <button class="btn axis" aria-pressed={x === a} onclick={() => (chosen = x)} data-testid={`axis-${x}`}><strong>{U(x)}</strong><span class="muted">{stateOf(x)}</span></button>
  {/each}
</div>

{#if running && !runHere && view.runAxis}
  <div class="banner note row" role="status" data-testid="other-axis">
    <span class="grow">{U(view.runAxis)} is being measured.</span>
    <button class="btn danger" disabled={view.link !== 'open' || !view.running} onclick={() => view.abort()}>Stop</button>
  </div>
{:else if !running && (blocked || blockedMeasure)}
  <p class="banner note" role="status" data-testid="blocked">{blocked ?? blockedMeasure}</p>
{/if}
{#if view.unavailableWhy(a)}<p class="banner note" role="status" data-testid={`unavailable-${a}`}>{U(a)} cannot be measured: {view.unavailableWhy(a)}</p>{/if}
{#if view.measureError[a] && !(v.kind === 'failed' && v.error === view.measureError[a])}<p class="banner warn" role="status" data-testid={`measure-error-${a}`}>Measure {U(a)}: {view.measureError[a]}</p>{/if}
{#if v.kind === 'cleared'}<p class="muted" data-testid={`cleared-${a}`}>The measurement of {U(a)} was cleared by a config reload or reconnect: a result belongs to the machine it was measured on. Measure again.</p>{/if}

{@render differ()}
{#if step < 3 && view.dropped[a]}<p class="warn-text" role="status" data-testid={`dropped-${a}`}>The check of {U(a)} was discarded: {view.dropped[a]}. Check again.</p>{/if}

<Steps {titles} current={step} running={runHere} {done}>
  {#if step === 1}
    <p>The daemon shakes the axis through a range of frequencies and listens to the accelerometer on the toolhead. The axis has to be homed.</p>
    <div class="row"><button class="btn primary big" data-testid={`home-${a}`} disabled={view.moveWhy !== null || view.unavailableWhy(a) !== null} title={view.moveWhy ?? undefined} onclick={() => view.home(a)}>Home {U(a)}</button></div>
  {:else if step === 2}
    <p>Bring the toolhead to the middle and raise Z well clear of the bed: nothing checks Z for you. Then check: nothing moves, and you see what the measurement will do.</p>
    {#if typeof p === 'string'}<p class="err" role="status" data-testid="field-error">{p}</p>{/if}
    {#if c?.error}
      <div class="banner warn" role="status" data-testid={`check-error-${a}`}>
        <p>Refused: {c.error}</p>
        {#if /no accelerometer/.test(c.error)}
          <p>The printer config must declare an accelerometer, on a board whose firmware reads it, and name it in <code>resonance-test</code>: see the user guide, "Calibration", section "Measuring resonances".</p>
        {/if}
      </div>
    {/if}
    <div class="row">
      <button class="btn primary big" data-testid={`check-${a}`} disabled={!free || blockedMeasure !== null || view.unavailableWhy(a) !== null || typeof p === 'string'} onclick={() => view.check(a)}>Check {U(a)}</button>
      {#if view.toMiddle}<button class="btn" data-testid="middle" disabled={middleWhy !== null} title={middleWhy ?? 'Move the homed ones of X and Y to the middle of the travel; Z stays (asks first)'} onclick={() => ask.arm('middle', middleText)}>Move to the middle…</button>{/if}
      {#if view.z !== null && view.z < LOW_Z}<button class="btn" data-testid="raise" disabled={middleWhy !== null} title={middleWhy ?? undefined} onclick={() => view.raise()}>Raise Z to {RAISED_Z} mm</button>{/if}
    </div>
    {#if ask.is('middle')}
      <AskLine text={middleText} yes="Move" no="Cancel" danger={false} onyes={middle} onno={() => ask.withdraw()} testid="middle-ask" />
    {/if}
    <details bind:open={rangeOpen} data-testid="range">
      <summary>Range and strength</summary>
      <div class="stack">
        <div class="form">
          <!-- Text inputs: a number input rewrites or hides what it cannot read. -->
          <label>From, Hz <input class="field" type="text" inputmode="decimal" autocomplete="off" data-testid="from" placeholder={view.band ? `config: ${view.band[0]}` : "config's"} bind:value={view.input.from} /></label>
          <label>To, Hz <input class="field" type="text" inputmode="decimal" autocomplete="off" data-testid="to" placeholder={view.band ? `config: ${view.band[1]}` : "config's"} bind:value={view.input.to} /></label>
          <label>Strength, mm/s² per Hz <input class="field" type="text" inputmode="decimal" autocomplete="off" data-testid="per-hz" placeholder="config's" bind:value={view.input.perHz} /></label>
          <label>Glide distance, mm <input class="field" type="text" inputmode="decimal" autocomplete="off" data-testid="glide" placeholder="config's" bind:value={view.input.glide} /></label>
          <label>Glide acceleration, mm/s² <input class="field" type="text" inputmode="decimal" autocomplete="off" data-testid="glide-accel" placeholder="config's" bind:value={view.input.glideAccel} /></label>
          <label>Acceleration limit, mm/s² <input class="field" type="text" inputmode="decimal" autocomplete="off" data-testid="accel" placeholder={view.cap ? `config: ${view.cap}` : "config's"} bind:value={view.input.maxAccel} /></label>
        </div>
        <p class="muted" data-testid="cap">An empty field takes the config's value{view.band ? ` (${view.band[0]} to ${view.band[1]} Hz)` : ''}. The range can be anything from {SWEEP_HZ[0]} to {SWEEP_HZ[1]} Hz. The strength is how hard it shakes: the acceleration at a frequency is this times the frequency, up to the limit. The glide is a slow travel back and forth under the shaking, which keeps friction from holding the head: from {GLIDE_MM[0]} to {GLIDE_MM[1]} mm, 0 for none. If the head sticks all the same, make the glide faster with more glide acceleration, or raise the strength. The limit can only be lowered{view.cap !== null ? `: at most ${view.cap} mm/s²` : ''}.</p>
      </div>
    </details>
  {:else if step === 3 && runHere}
    <p>The axis shakes and buzzes, rising in pitch, and glides slowly back and forth unless the glide is off.{view.measuring === null && view.link !== 'open' ? ' (As last seen: the daemon does not answer.)' : ''}</p>
    <div class="stack" data-testid="running">
      {#if view.progress.length}
        <p class="mono" data-testid="progress" aria-live="polite">{view.progress.at(-1)}</p>
      {:else}
        <p class="muted">Progress appears with the daemon's next line.</p>
      {/if}
      <div class="row">
        <button class="btn danger big" data-testid="abort" disabled={view.link !== 'open' || !view.running} onclick={() => view.abort()}>Stop the measurement</button>
      </div>
      <p class="muted">Stop ends the shaking within about 1.5 s, without a result and without a fault; the toolhead stays where it is then, at most the glide's travel and a few millimetres from the start. Leaving this page does not stop it.</p>
      {#if view.progress.length > 1}<details><summary>All lines</summary><pre class="out">{view.progress.join('\n')}</pre></details>{/if}
    </div>
  {:else if step === 3 && ok}
    <p data-testid={`measure-note-${a}`}>
      Measuring {U(a)} shakes the printer for about {fmt(ok.duration_s, 0, 's')}, from {ok.band[0]} to {ok.band[1]} Hz at up to {ok.max_accel} mm/s². The toolhead moves {fmt(ok.travel[0], 2)} to {ok.travel[1] >= 0 ? '+' : ''}{fmt(ok.travel[1], 2)} mm around {fmt(ok.start, 2)} and ends where it began.
    </p>
    <div class="row">
      <button class="btn primary big" data-testid={`measure-${a}`} disabled={measureWhy !== null} onclick={() => ask.arm('measure', measureText)}>Measure {U(a)}…</button>
    </div>
    {#if ask.is('measure')}
      <AskLine text={measureText} yes={`Measure ${U(a)}`} no="Cancel" danger={false} onyes={measure} onno={() => ask.withdraw()} testid="measure-ask" />
    {/if}
    <p class="muted">The check stands for {CHECK_TTL_MS / 1000} s, and only while nothing moves or changes.</p>
    <details>
      <summary>All figures of the check</summary>
      <dl class="facts" data-testid={`check-result-${a}`}>
        <div><dt>Sensor</dt><dd>accelerometer <code>{ok.accel}</code> on <code>{ok.device}</code> at {ok.sample_rate} Hz {#if ok.chip_id != null}(answered, chip id {hex(ok.chip_id)}){/if}</dd></div>
        <div><dt>Sweep</dt><dd class="num">{ok.band[0]} to {ok.band[1]} Hz in {fmt(ok.duration_s, 1, 's')}</dd></div>
        <div><dt>Acceleration</dt><dd class="num">{ok.accel_per_hz === undefined ? '' : `${ok.accel_per_hz} mm/s² per Hz, `}up to {ok.max_accel} mm/s²</dd></div>
        {#if ok.glide_distance !== undefined}<div><dt>Glide</dt><dd class="num">{ok.glide_distance === 0 ? 'none' : `${ok.glide_distance} mm back and forth${ok.glide_accel === undefined ? '' : ` at ${ok.glide_accel} mm/s²`}`}</dd></div>{/if}
        <div><dt>Travel</dt><dd class="num">{fmt(ok.travel[0], 2)} to {ok.travel[1] >= 0 ? '+' : ''}{fmt(ok.travel[1], 2)} mm from {fmt(ok.start, 2)} (a stop at any moment included)</dd></div>
        <div><dt>Peak speed</dt><dd class="num">{fmt(ok.peak_velocity, 1, 'mm/s')} (a stop at any moment included)</dd></div>
        <div><dt>Segments</dt><dd class="num">{fmt(ok.segment_rate, 0)} of {fmt(ok.segment_capacity, 0)} per second; smallest lobe {fmt(ok.min_lobe_usteps, 2)} microsteps</dd></div>
      </dl>
    </details>
  {:else}
    <div class="stack" data-testid={`result-${a}`}>
      {#if v.kind === 'failed'}
        <p class="banner warn" role="status" data-testid={`failed-${a}`}>{U(a)}: the latest run gave no result: {v.error}</p>
        {#if stuck}<p data-testid={`stuck-${a}`}>On this page: press <strong>Measure again</strong>. Under <strong>Range and strength</strong>, fill in what the command in the message sets (<code>--accel-per-hz</code> is the strength) and empty the other fields.</p>{/if}
      {/if}
      {#if response && responsePlot}
        <div data-testid={`response-${a}`}>
          <ResonancePlot model={responsePlot} label={`Measured frequency response of ${U(a)} in the latest run, ${response.band[0]} to ${response.band[1]} Hz`} />
        </div>
        <details>
          <summary>The figures of this run</summary>
          <ul>{#each response.output as l, i (i)}<li>{l}</li>{/each}</ul>
        </details>
      {/if}
      {#if samples > 0}
        <div class="row"><button class="btn" data-testid={`save-samples-${a}`} disabled={view.saving || !view.linked} onclick={() => void view.saveSamples(a)}>{view.saving ? 'Fetching the samples…' : 'Save the samples (CSV)'}</button></div>
        {#if view.saveError[a]}<p class="banner warn" role="status" data-testid={`save-error-${a}`}>The samples were not saved: {view.saveError[a]}</p>{/if}
      {/if}
      {#if r}
        {#if old}<p class="muted" data-testid={`older-${a}`}>Below is an earlier run of {U(a)}, measured at {fmt(r.t_s, 0)} s. Measure again, or pick one of its shapers yourself under <strong>All shapers and the figures</strong>.</p>{/if}
        {#if hasMissing(r)}<p class="banner warn" role="status" data-testid={`missing-${a}`}>Some values in the daemon's result are not numbers: they show as – and their points are left out of the plot.</p>{/if}
        {#if r.unresolved}
          <p class="banner warn" role="status" data-testid={`unresolved-${a}`}>{#if r.advice}No shaper is recommended: {r.advice}.{:else if r.by_magnitude}The resonances were found from the height of the response alone, because the sample times or the phase could not be used. That cannot show a sensor that clips or a resonance above the range, so no shaper is recommended. Measure again.{:else}The resonance frequency is not clear, so no shaper is recommended. Check the accelerometer's mounting and measure again.{/if}{#if !old} You can still pick one yourself under <strong>All shapers and the figures</strong>: check it with a test print.{/if}</p>
        {/if}
        {#if r.warning && !r.unresolved}
          <p class="banner warn" role="status" id={`${uid}-estimate`} data-testid={`estimate-${a}`}>{r.warning} Check with a test print.</p>
        {/if}
        {#if r.flagged && !r.unresolved}
          <p class="banner warn" role="status" data-testid={`flagged-${a}`}>No shaper reaches the 10 % target: the one with the least worst case is suggested. It is the best available, not a good one.</p>
        {/if}
        <ul class="modes" data-testid={`modes-${a}`}>
          {#each r.modes as md, i (i)}
            <li>Resonance <strong class="num">{fmt(md.frequency, 1)} Hz</strong>, damping <span class="num">{damping(md)}</span> {#if md.poorly_resolved}<em>(frequency not clear)</em>{/if}</li>
          {/each}
        </ul>
        {#if best && !r.unresolved}
          <p data-testid={`suggested-${a}`}>{old ? 'It suggested' : 'Suggested'}: <strong>{best.shaper} at {fmt(best.frequency, 1)} Hz</strong> ({left(r, best)} if the frequency is up to {fmt(r.tolerance * 100, 0)} % off).</p>
        {/if}
      {/if}
      {#if ap?.ok}
        <div class="banner note" role="status" data-testid={`applied-${a}`}>
          {#each ap.ok.output as l, i (i)}<p>{l}</p>{/each}
          {#if !ap.ok.saved}<p>This printer's daemon is older and does not save it: it is lost at a restart.</p>{/if}
        </div>
      {:else if ap?.error}
        <p class="banner warn" role="status" data-testid={`apply-error-${a}`}>Apply refused: {ap.error}</p>
      {/if}
      <p class="muted" data-testid={`in-force-${a}`}>{inForce ? `In force on ${U(a)} now: ${inForce.type}${inForce.frequency !== null ? ` at ${fmt(inForce.frequency, 1)} Hz` : ''}.` : `No shaper is in force on ${U(a)}.`}</p>
      {#if r && best && !old && !r.unresolved && ((ap?.ok && !ap.ok.saved) || ap?.error)}
        <ConfigText text={r.config_text} id={a} what={`The suggested shaper as config text, for the axis "${a}" block:`} />
      {/if}
      <div class="row">
        {#if r && best && !old && !r.unresolved}
          <button class="btn primary big" data-testid={`apply-${a}-${best.shaper}`} disabled={!free || blocked !== null} aria-describedby={r.warning ? `${uid}-estimate ${uid}-apply` : `${uid}-apply`} onclick={() => view.apply(a, best.shaper)}>Apply {best.shaper} to {U(a)}</button>
          <button class="btn" data-testid={`again-${a}`} onclick={() => { again[a] = true; if (stuck) rangeOpen = true; }}>Measure again</button>
        {:else}
          <button class="btn primary big" data-testid={`again-${a}`} onclick={() => { again[a] = true; if (stuck) rangeOpen = true; }}>Measure again</button>
        {/if}
      </div>
      {#if r && best && !old && !r.unresolved}<p class="muted" id={`${uid}-apply`}>Apply uses it from now on and saves it in the printer's saved data.</p>{/if}
      {#if r && model}<ResonancePlot {model} label={`Frequency response of ${U(a)}: measured and after each shaper, ${r.check.band[0]} to ${r.check.band[1]} Hz`} />{/if}
      {#if r}
        <details>
          <summary>All shapers and the figures</summary>
          <div class="stack">
            <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
            <div class="scroll" role="region" tabindex="0" aria-label={`Shapers for ${U(a)}`}>
              <table data-testid={`candidates-${a}`}>
                <thead>
                  <tr><th scope="col">Shaper</th><th scope="col">Hz</th><th scope="col">Damping</th><th scope="col">Remaining</th><th scope="col">Worst ±{fmt(r.tolerance * 100, 0)} %</th><th scope="col">10 % target</th><th scope="col">Length</th><th scope="col">Corner</th><th scope="col"><span class="sr">Apply</span></th></tr>
                </thead>
                <tbody>
                  {#each r.candidates as k, i (k.shaper)}
                    <tr class:suggested={i === r.suggested && !r.unresolved}>
                      <th scope="row">{k.shaper} {#if i === r.suggested && !r.unresolved}<span class="tag">← suggested</span>{/if}</th>
                      <td class="num">{fmt(k.frequency, 1)}</td>
                      <td class="num">{fmt(k.damping, 2)}</td>
                      <td class="num">{leftText(r, k.remaining, true)}</td>
                      <td class="num">{leftText(r, k.worst)}</td>
                      <td>{r.unresolved ? 'not known' : k.passes ? '✓ meets' : '✗ above'}</td>
                      <td class="num">{fmt(k.length_ms, 1)} ms</td>
                      <td class="num">{fmt(k.corner_cut_mm, 3)} mm</td>
                      <td><button class="btn sm" data-testid={`pick-${a}-${k.shaper}`} disabled={!free || blocked !== null} aria-label={`Apply ${k.shaper} to ${U(a)}`} onclick={() => view.apply(a, k.shaper)}>Apply</button></td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            </div>
            <ul class="help">
              <li><strong>Remaining</strong>: the predicted ringing left after a corner, compared with no shaper. <strong>Worst</strong>: the same if the real frequency is up to {fmt(r.tolerance * 100, 0)} % off. <strong>Suggested</strong>: the shortest shaper whose remaining and worst are both 10 % or less. Length and corner: how long the shaper is and how much it rounds a corner; shorter is better.</li>
              <li data-testid="floor">The prediction is for the commanded motion. The motors' steps add a little ringing of their own that no shaper removes, less with more microsteps.</li>
            </ul>
            <p class="muted num">Ran {fmt(r.check.band[0], 0)} to {fmt(r.check.band[1], 0)} Hz at up to {fmt(r.check.max_accel, 0)} mm/s², {fmt(r.t_s, 0)} s after the daemon started. {r.samples} samples, {r.lost} lost, {r.overflows} FIFO overflows, alignment within {fmt(r.alignment_ms, 1)} ms, scale {fmt(r.scale, 2)}.</p>
          </div>
        </details>
      {/if}
    </div>
  {/if}
</Steps>

<style>
  .axis {
    height: auto;
    min-height: 44px;
    display: inline-flex;
    gap: var(--s2);
    align-items: center;
  }
  .axis .muted {
    color: var(--text-2);
  }
  .modes {
    margin: 0;
    padding-left: var(--s5);
    list-style: disc;
  }
  .scroll {
    overflow-x: auto;
  }
  table {
    border-collapse: collapse;
    width: 100%;
    font-size: var(--f-sm);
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
    color: var(--accent-text);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
</style>
