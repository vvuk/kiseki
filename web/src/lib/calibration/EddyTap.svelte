<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The eddy probe's tap, under the calibration's steps: only for a probe
  // with a `tap` block. What it shows is the daemon's; a refusal shows
  // where every command's does.
  import type { EddyCalibrationObj, EddyTap, GcodeOffsetObj, ProbeObj } from '../api/types';
  import AskButton from '../control/AskButton.svelte';
  import { Ask } from '../control/ask.svelte';
  import { passingWhy, reasons, runningWhy, SENDING_WHY, stateWhy } from '../control/controls';
  import { bedText } from '../control/homing';
  import { dash, fmt } from '../monitor/format';
  import type { EddyCalView } from './eddy.svelte';
  import { runLines, runningTool, SENSITIVITY_OP, stopText, TAP_HOME, TAPPING } from './tools';

  let { view, eddy, tap }: { view: EddyCalView; eddy: EddyCalibrationObj; tap: EddyTap } = $props();

  const app = $derived(view.app);
  const daemon = $derived(view.daemon);
  const homed = $derived(view.toolhead?.homed ?? null);
  const last = $derived(eddy.probe ? (view.objs.get<ProbeObj>(eddy.probe)?.last ?? null) : null);
  const live = $derived(view.objs.get<GcodeOffsetObj>('gcode_offset')?.z ?? null);
  const running = $derived.by(() => {
    const r = runningTool(view.objs, app);
    return r?.tool === 'eddy-probe' && r.stop === 'machine.abort' ? r : null;
  });
  const progress = $derived(daemon?.queue_running === 'eddy.sensitivity' ? (runLines(app.events, SENSITIVITY_OP, /^eddy\.sensitivity: /).at(-1) ?? null) : null);
  const HALT = stopText(TAPPING);

  const why = $derived(
    !view.linked
      ? 'Not connected'
      : !view.ready
      ? SENDING_WHY
      : (reasons(stateWhy(app), daemon?.summary ?? null).tuneLine ??
          (daemon?.queue_running ? runningWhy(daemon.queue_running) : (['gcode.run', 'eddy.sensitivity', 'eddy.sensitivity_apply', 'eddy.offset_apply'] as const).some((m) => app.isBusy(m)) ? SENDING_WHY : null)),
  );
  const homeWhy = $derived(why ?? (homed?.x && homed.y ? null : 'Home X and Y first'));
  const measureWhy = $derived(why ?? (homed?.x && homed.y && homed.z ? null : 'Home all axes first'));

  const homeText = $derived(bedText(app, 'Home Z by tap? The nozzle touches the bed several times: both must be clean.'));
  const measureText = $derived(bedText(app, 'Measure the sensitivity? The nozzle touches the bed again and again for about two minutes: both must be clean. Nothing is saved.'));
  const applyText = $derived(`Use a sensitivity of ${fmt(tap.measured?.recommended_hz, 0, 'Hz')} from the next tap on (now ${fmt(tap.sensitivity_hz, 0, 'Hz')})? It is saved.`);
  const offsetText = $derived(`Add the live Z offset, ${fmt(live, 3, 'mm')}, to the tap's adjust and set it to 0? It is saved. Nothing moves.`);

  // Asked about exactly these values: the target is the question's text.
  const now = (k: string) => (k === 'home' ? [homeWhy, homeText] : k === 'measure' ? [measureWhy, measureText] : k === 'apply' ? [tap.measured ? why : 'Not measured', applyText] : [why, offsetText]);
  const ask = new Ask<string>((k, q) => now(k)[0] === null && now(k)[1] === q);
  function send(k: 'home' | 'measure' | 'apply' | 'offset') {
    if (now(k)[0] !== null || !ask.take(k)) return;
    if (k === 'home') void app.run('gcode.run', { line: TAP_HOME });
    else void app.run(k === 'measure' ? 'eddy.sensitivity' : k === 'apply' ? 'eddy.sensitivity_apply' : 'eddy.offset_apply', {});
  }
</script>

<section class="stack" data-testid="eddy-tap">
  <h3>Tap</h3>
  <p class="muted">The nozzle touches the bed and the probe sees it. The nozzle and the bed must be clean.</p>
  <dl class="facts">
    <div>
      <dt>Last homing by tap</dt>
      <dd class="num" data-testid="tap-homed">{#if tap.homed}{homed?.z ? '' : 'Z is not homed now; '}bed {fmt(tap.homed.z, 3, 'mm')} from the Z 0 before, spread {fmt(tap.homed.spread, 3, 'mm')}, {tap.homed.samples} of {tap.homed.taps} taps used{:else}none yet{/if}</dd>
    </div>
    <div>
      <dt>Correction</dt>
      <dd class="num" data-testid="tap-correction">{#if eddy.correction}in force: offset {fmt(eddy.correction.offset_mm, 3, 'mm')}, scale {fmt(eddy.correction.scale, 3)}{:else}none in force{/if}</dd>
    </div>
    {#if last}
      <div>
        <dt>Last probed point</dt>
        <dd class="num" data-testid="tap-last">bed {fmt(last.z, 3, 'mm')}, spread {fmt(last.spread, 3, 'mm')}, {last.samples} readings, by {last.method}</dd>
      </div>
    {/if}
    <div><dt>Sensitivity</dt><dd class="num" data-testid="tap-sensitivity">{fmt(tap.sensitivity_hz, 0, 'Hz')}</dd></div>
    <div><dt>Adjust</dt><dd class="num" data-testid="tap-adjust">{fmt(tap.adjust_mm, 3, 'mm')}</dd></div>
    <div><dt>Live Z offset</dt><dd class="num">{live === null ? dash : fmt(live, 3, 'mm')}</dd></div>
    {#if tap.measured}
      {@const f = tap.measured}
      <div>
        <dt>Measured sensitivity</dt>
        <dd class="num" data-testid="tap-measured">{fmt(f.lowest_hz, 0)} to {fmt(f.highest_hz, 0, 'Hz')}, use {fmt(f.recommended_hz, 0, 'Hz')}; it presses {fmt(f.press_mm, 3, 'mm')}, at most {fmt(f.press_max_mm, 3, 'mm')}</dd>
      </div>
    {/if}
  </dl>
  {#if running}
    <p role="status" data-testid="tap-running">Running: {running.text}{progress ? `, ${progress}` : ''}.</p>
    <div class="row">
      <button class="btn danger big" disabled={view.link !== 'open'} onclick={() => void app.run('machine.abort', {})} data-testid="tap-stop">{HALT.label}</button>
      <span class="muted">{HALT.after}</span>
    </div>
  {/if}
  <div class="row">
    <AskButton {ask} key="home" text={homeText} onyes={() => send('home')} askid="tap-ask-home" class="btn" data-testid="tap-home" disabled={homeWhy !== null} title={homeWhy ?? homeText} onclick={() => ask.arm('home', homeText)}>Home Z by tap…</AskButton>
    <AskButton {ask} key="measure" text={measureText} onyes={() => send('measure')} askid="tap-ask-measure" class="btn" data-testid="tap-measure" disabled={measureWhy !== null} title={measureWhy ?? measureText} onclick={() => ask.arm('measure', measureText)}>Measure sensitivity…</AskButton>
    {#if tap.measured}<AskButton {ask} key="apply" text={applyText} onyes={() => send('apply')} askid="tap-ask-apply" danger={false} class="btn" data-testid="tap-apply" disabled={why !== null} title={why ?? applyText} onclick={() => ask.arm('apply', applyText)}>Use {fmt(tap.measured.recommended_hz, 0, 'Hz')}…</AskButton>{/if}
    <AskButton {ask} key="offset" text={offsetText} onyes={() => send('offset')} askid="tap-ask-offset" danger={false} class="btn" data-testid="tap-offset" disabled={why !== null} title={why ?? offsetText} onclick={() => ask.arm('offset', offsetText)}>Save Z offset…</AskButton>
  </div>
  {#if !running && measureWhy && !passingWhy(measureWhy)}<p class="muted" data-testid="tap-why">{measureWhy}</p>{/if}
  {#if ask.key}<p role="status" data-testid="tap-question">{ask.target}</p>{/if}
</section>
