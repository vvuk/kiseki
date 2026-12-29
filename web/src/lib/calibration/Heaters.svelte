<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Calibrating a heater: heater and method, target, the run, the result.
     The steps and the requests are `HeaterCalView`'s. -->
<script lang="ts">
  import { passingWhy } from '../control/controls';
  import AskButton from '../control/AskButton.svelte';
  import { Ask } from '../control/ask.svelte';
  import { fmt } from '../monitor/format';
  import type { HeaterPidGains } from '../api/types';
  import ConfigText from './ConfigText.svelte';
  import Steps, { type Done } from './Steps.svelte';
  import type { HeaterCalView } from './heater-view.svelte';

  let { view }: { view: HeaterCalView } = $props();
  const uid = $props.id();

  const TITLES = ['Choose the heater and the method', 'Set the target', 'Calibrate', 'Result'] as const;
  const METHODS = { model: 'Model', pid: 'PID' } as const;
  const CONTROL: Record<string, string> = { model: 'model', pid: 'PID', 'bang-bang': 'on/off' };
  const h = $derived(view.heater);
  const obj = $derived(view.obj(h));
  const num = $derived(view.targetNum);
  const step = $derived(view.step);
  const run = $derived(view.running);
  const runObj = $derived(view.obj(run?.heater ?? null));
  const entry = $derived(view.entry);
  const r = $derived(entry?.result ?? null);
  // PID asked for, a model came back: a daemon that does not know PID.
  const ranModel = $derived(view.answer?.heater === view.shown && view.answer.method === 'pid' && !view.answer.result.pid);
  const goWhy = $derived(view.blocked ?? (h === null ? 'No heater' : num.ok ? null : num.why));
  const name = $derived(step === 4 ? entry?.heater : step === 3 ? run?.heater : h);
  const done = $derived<Done[]>(
    step === 2
      ? [`${h}, ${METHODS[view.method]}`]
      : step === 3
        ? [[run?.heater, run?.mine && METHODS[run.mine]].filter(Boolean).join(', '), runObj?.target ? fmt(runObj.target, 0, '°C') : null]
        : [name, null, entry?.error ? 'failed' : null],
  );
  const question = $derived(
    `Calibrate ${h} (${METHODS[view.method]}) at ${num.ok ? num.value : '–'} °C? It heats up now and takes several minutes.${view.method === 'model' && view.fan ? ` Fan ${view.fan} runs at full for a part of it.` : ''}`,
  );
  // Asked about exactly this heater, method, target and fan.
  const ask = new Ask<string>((_, q) => goWhy === null && step === 2 && q === question);
  function go() {
    if (goWhy === null && ask.take('go')) void view.calibrate();
  }
  // The run's own error is in the result too: said once, there.
  const failure = $derived(step === 4 && entry?.error && view.failure?.includes(entry.error) ? null : view.failure);
  /** The PID gains in force from this result; null: none (not saved). */
  const inForce = $derived(r?.saved ? (entry?.gains === 'aggressive' ? 'aggressive' : 'standard') : null);
  const GAINS = [
    { id: 'standard', label: 'Standard gains', what: 'Overshoots less' },
    { id: 'aggressive', label: 'More aggressive gains', what: 'Recovers sooner, overshoots more' },
  ] as const;
  const gainsText = (g: HeaterPidGains) => `kp ${fmt(g.kp, 4)}, ki ${fmt(g.ki, 6)}, kd ${fmt(g.kd, 3)}`;
</script>

{#if failure}<p class="banner warn" role="alert" data-testid="heater-failure">{failure}</p>{/if}

{#if view.heaters.length === 0}
  <p class="muted" data-testid="heater-none">No heaters to show: the printer serves none now.</p>
{:else}
  <Steps titles={TITLES} current={step} {done} running={step === 3}>
    {#if step === 1}
      <fieldset data-testid="heater-choice">
        <legend>Heater</legend>
        {#each view.heaters as x (x.name)}
          <label class="pick">
            <input type="radio" name={`${uid}-h`} value={x.name} checked={x.name === h} onchange={() => view.pick(x.name)} data-testid={`heater-${x.name}`} />
            <span><strong>{x.name}</strong><span class="muted">{fmt(x.value.temp, 1, '°C')} now, control {CONTROL[x.value.control ?? ''] ?? x.value.control ?? '–'}, at most {fmt(x.value.max_target, 0, '°C')}</span></span>
          </label>
        {/each}
      </fieldset>
      <fieldset>
        <legend>Method</legend>
        <label class="pick">
          <input type="radio" name={`${uid}-m`} value="model" bind:group={view.method} data-testid="method-model" />
          <span><strong>Model</strong><span class="muted">Holds more closely, knows the fan, notices a sensor that reads wrong. Best for a hotend. The heater must be cold.</span></span>
        </label>
        <label class="pick">
          <input type="radio" name={`${uid}-m`} value="pid" bind:group={view.method} data-testid="method-pid" />
          <span><strong>PID</strong><span class="muted">The control most firmware uses. May start warm.</span></span>
        </label>
      </fieldset>
      <div class="row"><button class="btn primary big" data-testid="heater-next" onclick={() => (view.form = 2)}>Next: the target</button></div>
    {:else if step === 2}
      <p>
        {#if view.method === 'pid'}Use the temperature you print at. The first swing goes a few degrees past it, so leave room below the heater's max-temp.{:else}Use the temperature you print at. The heater has to be cold and steady to start: it is at {fmt(obj?.temp, 1, '°C')} now.{/if}
      </p>
      <div class="form">
        <label>Target, °C (at most {fmt(obj?.max_target, 0)})
          <input class="field" type="text" inputmode="decimal" autocomplete="off" value={view.target} oninput={(e) => (view.typed = e.currentTarget.value)} aria-invalid={!num.ok} data-testid="heater-target" /></label>
        {#if view.method === 'model' && view.fans.length}
          <label>Fan that blows on it
            <select class="field" bind:value={view.fan} data-testid="heater-fan">
              <option value="">none</option>
              {#each view.fans as f (f)}<option value={f}>{f}{view.isPartFan(f) ? ' (part cooling)' : ''}</option>{/each}
            </select></label>
        {/if}
      </div>
      {#if goWhy && !passingWhy(goWhy)}<p class="warn-text" id={`${uid}-why`} data-testid="heater-why">{goWhy}</p>{/if}
      <div class="row">
        <AskButton {ask} key="go" text={question} onyes={go} askid="heater-ask" danger={false} class="btn primary big" disabled={goWhy !== null} title={goWhy ?? undefined} aria-describedby={goWhy && !passingWhy(goWhy) ? `${uid}-why` : undefined} onclick={() => ask.arm('go', question)} data-testid="heater-start">Calibrate {h}…</AskButton>
        <button class="btn" onclick={() => (view.form = 1)} data-testid="heater-back">Back</button>
      </div>
      <p class="muted" data-testid="heater-what">It heats up at once and takes several minutes.{view.method === 'model' && view.fan ? ` Fan ${view.fan} runs at full for a part of it.` : ''}</p>
    {:else if step === 3}
      <dl class="facts">
        <div><dt>{run?.heater ?? 'Heater'} now</dt><dd class="num" data-testid="heater-now">{fmt(runObj?.temp, 1, '°C')}</dd></div>
        {#if runObj?.target}<div><dt>Target</dt><dd class="num">{fmt(runObj.target, 1, '°C')}</dd></div>{/if}
      </dl>
      {#if view.lines.length}
        <p class="mono" aria-live="polite" data-testid="heater-progress">{view.lines.at(-1)}</p>
        {#if view.lines.length > 1}<pre class="out">{view.lines.slice(0, -1).join('\n')}</pre>{/if}
      {/if}
      <p class="muted">It takes several minutes and goes on without this page. Stop turns the heater off, without a fault.</p>
      <div class="row"><button class="btn danger big" disabled={view.app.link !== 'open'} onclick={() => view.stopRun()} data-testid="heater-stop">Stop</button></div>
    {:else if entry}
      {#if entry.error}<p class="banner warn" role="status" data-testid="heater-error">{entry.heater}: the last run gave no result: {entry.error}</p>{/if}
      {#if ranModel}<p class="banner warn" role="status" data-testid="heater-old">This printer's daemon is older and does not know the PID method: it ran the model calibration instead.</p>{/if}
      {#if r}
        {#if entry.error}<p class="muted">From the run before it:</p>{/if}
        {#if entry.cleared}
          <p class="muted">Calibrated before the config was reloaded or the printer reconnected.</p>
        {/if}
        {#if r.saved}
          <p data-testid="heater-saved"><strong>{entry.heater}</strong> uses this now{entry.gains === 'aggressive' ? ', with the more aggressive gains' : ''}. Saved to <code>{r.saved}</code>.</p>
        {:else if r.not_saved}
          <p class="banner" role="alert" data-testid="heater-not-saved">Not saved and not in force: {r.not_saved}</p>
        {:else}
          <p class="banner warn" role="status" data-testid="heater-unsaved">This printer's daemon is older and saves nothing.</p>
        {/if}
        {#if r.model}
          <dl class="facts" data-testid="heater-model">
            <div><dt>Gain</dt><dd class="num">{fmt(r.model.gain, 0, '°C')}</dd></div>
            <div><dt>Time constant</dt><dd class="num">{fmt(r.model.time_constant, 0, 's')}</dd></div>
            <div><dt>Dead time</dt><dd class="num">{fmt(r.model.dead_time, 1, 's')}</dd></div>
            <div><dt>Fan loss</dt><dd class="num">{fmt(r.model.fan_loss * 100, 0, '%')}</dd></div>
            {#if r.model.power_fall}
              <div><dt>Power fall per 100 °C</dt><dd class="num">{fmt(r.model.power_fall, 2)}</dd></div>
            {/if}
            <div><dt>Misfit (rms)</dt><dd class="num">{fmt(r.rms, 3, '°C/s')}</dd></div>
          </dl>
        {:else if r.pid}
          {@const aggressive = entry.gains === 'aggressive'}
          <dl class="facts" data-testid="heater-pid">
            <div><dt>Gains</dt><dd class="num">{gainsText(aggressive ? r.pid.ziegler_nichols : r.pid.gains)}</dd></div>
            <div><dt>Period</dt><dd class="num">{fmt(r.pid.period, 1, 's')}</dd></div>
            <div><dt>Swing</dt><dd class="num">{fmt(r.pid.swing, 1, '°C')}</dd></div>
          </dl>
        {/if}
        {#if !r.saved}<ConfigText text={r.config_text} id="heater" what={`The result as config text, for the heater "${entry.heater}" block:`} />{/if}
      {/if}
      <div class="row">
        <button class="btn primary big" onclick={() => view.again()} data-testid="heater-again">Calibrate again or another heater</button>
      </div>
      {#if r?.pid && !entry.error && !entry.cleared && view.last}
        <!-- Two fixed choices: a second press never undoes the first. -->
        <div class="stack" role="group" aria-label="Which gains to use">
          {#each GAINS as g (g.id)}
            <div class="row">
              <button class="btn" aria-pressed={inForce === g.id} disabled={inForce === g.id || view.applyWhy !== null} title={view.applyWhy ?? undefined} aria-describedby={`${uid}-${g.id}`} onclick={() => view.apply(g.id)} data-testid={`heater-apply-${g.id}`}>{inForce === g.id ? `${g.label}: in use` : `Use the ${g.label.toLowerCase()}`}</button>
              <span class="muted grow" id={`${uid}-${g.id}`}>{g.what}: {gainsText(g.id === 'standard' ? r.pid.gains : r.pid.ziegler_nichols)}</span>
            </div>
          {/each}
          <p class="muted">Saved at once.{view.applyWhy && !passingWhy(view.applyWhy) ? ` ${view.applyWhy}.` : ''}</p>
        </div>
      {/if}
    {/if}
  </Steps>
{/if}
