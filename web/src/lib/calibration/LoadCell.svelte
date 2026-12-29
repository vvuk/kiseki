<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The load cell: check the reading, home, measure the delay, home Z
     again. Console lines (`gcode.run`); their answers are the console's
     rows, which the daemon replays, so a reload shows the same step. -->
<script lang="ts">
  import { untrack } from 'svelte';
  import type { Objects } from '../api/objects';
  import type { DaemonObj, ProbeObj, ToolheadObj } from '../api/types';
  import AskButton from '../control/AskButton.svelte';
  import { Ask } from '../control/ask.svelte';
  import { bedText, homeAsk } from '../control/homing';
  import { passingWhy, reasons, runningWhy, SENDING_WHY, stateWhy } from '../control/controls';
  import type { App } from '../shell/app.svelte';
  import Steps from './Steps.svelte';
  import { HALTING, stopText, type Running } from './tools';

  let { app, objs, running }: { app: App; objs: Objects; running: Running | null } = $props();
  const uid = $props.id();

  const READ = 'LOAD_CELL_READ';
  const DELAY = 'LOAD_CELL_CALIBRATE_DELAY';
  const TITLES = ['Check the reading', 'Home all axes', 'Measure the delay', 'Home Z again'] as const;

  const daemon = $derived(objs.get<DaemonObj>('daemon'));
  const homed = $derived(objs.get<ToolheadObj>('toolhead')?.homed ?? null);
  const allHomed = $derived(!!homed && homed.x && homed.y && homed.z);
  const zHomesOnIt = $derived(objs.members<ProbeObj>('probes').some((p) => p.value.kind === 'load_cell' && p.value.z_endstop));
  const rows = (cmd: string) => app.console.filter((r) => new RegExp(`^\\s*${cmd}\\b`, 'i').test(r.line));
  const reads = $derived(rows(READ));
  const delay = $derived(rows(DELAY).at(-1) ?? null);

  const line = $derived(running?.tool === 'load-cell' ? running.text : null);
  const reading = $derived(line !== null && /READ/i.test(line));
  const measuring = $derived(line !== null && !reading);
  /** Why the last reading is no good, or null: it failed, or readings in
   *  it did (the command's own words, `LOAD_CELL_READ`). */
  const badRead = $derived.by(() => {
    const r = reads.at(-1);
    if (!r) return null;
    if (r.error) return r.error;
    const t = r.output.join('\n');
    if (/^raw: no good reading/m.test(t)) return 'no reading was good';
    const n = Number(/, (\d+) failed,/.exec(t)?.[1] ?? 0);
    return n > 0 ? `${n} readings failed` : null;
  });
  const measured = $derived(delay !== null && !delay.error);
  /** Z was homed after the delay was measured (or the log no longer
   *  reaches back that far): the result is old news then, and the step
   *  follows the homing again. */
  const rehomed = $derived.by(() => {
    const t = delay?.t_s;
    if (t == null) return false;
    return app.events.some((e) => e.t_s > t && e.motors?.change === 'homed' && e.motors.axis === 'z') || (app.events[0]?.t_s ?? t) > t;
  });
  const step = $derived(measuring ? 3 : measured && (!rehomed || homed?.z) ? 4 : allHomed ? 3 : badRead ? 1 : reads.length || delay ? 2 : 1);
  const HALT = stopText(HALTING);

  const why = $derived(
    reasons(stateWhy(app), daemon?.summary ?? null).tuneLine ??
      (daemon?.queue_running ? runningWhy(daemon.queue_running) : app.isBusy('gcode.run') || app.isBusy('machine.home') || app.isBusy('machine.force_move') ? SENDING_WHY : null),
  );
  const delayWhy = $derived(why ?? (!zHomesOnIt ? 'Z does not home on the load cell, and the delay is measured only then' : !allHomed ? 'Home all axes first' : null));
  const pressed = $derived(app.onBed.text !== null);
  // The delay, or a homing (its axes) after the nozzle was on the bed.
  const ask = new Ask<string[]>((k, axes) => (k === 'delay' ? delayWhy === null : why === null && pressed && axes.join() === (step === 4 && homed?.x && homed.y ? 'z' : '')));
  function read() {
    if (why === null) void app.run('gcode.run', { line: READ });
  }
  function home(axes: string[]) {
    if (why !== null) return;
    if (pressed) ask.arm('home', axes);
    else void app.run('machine.home', { axes });
  }
  function homeAnyway() {
    const q = why === null ? ask.take('home') : null;
    if (q) void app.run('machine.home', { axes: q.target });
  }
  function measure() {
    if (delayWhy === null && ask.take('delay')) void app.run('gcode.run', { line: DELAY });
  }
  // The reading unfolds by itself where it is what the step is about.
  let open = $state(untrack(() => step < 3));
</script>

{#snippet stop(testid: string, label = 'Stop')}
  <button class="btn danger big" disabled={app.link !== 'open'} onclick={() => void app.run('machine.abort', {})} data-testid={testid}>{label}</button>
{/snippet}

{#snippet lines()}
  {@const last = reads.at(-1)}
  {@const before = reads.at(-2)}
  {#if reading}<p role="status" data-testid="lc-reading">Reading for 10 s. Nothing moves.</p>{/if}
  {#if last}
    {#if last.error}<p class="banner warn" role="status" data-testid="lc-read-error">{last.error}</p>{/if}
    {#if badRead && !last.error}<p class="banner warn" role="status" data-testid="lc-read-bad">This reading is not usable: {badRead}. Check the wiring and the config first, then read again.</p>{/if}
    {#if last.output.length}<pre class="out" data-testid="lc-read">{last.output.join('\n')}</pre>{/if}
    {#if before?.output.length}<details><summary>The reading before it</summary><pre class="out">{before.output.join('\n')}</pre></details>{/if}
  {/if}
  <ul class="help">
    <li>No reading may have failed, and <code>spread</code> must be below your <code>tare-spread</code>.</li>
    <li>Read again while you push the nozzle up gently. If <code>mean</code> goes up, <code>direction</code> is <code>"positive"</code>; if it goes down, <code>"negative"</code>.</li>
  </ul>
{/snippet}

{#snippet check()}
  <details bind:open data-testid="lc-check">
    <summary>The load cell's reading</summary>
    <div class="stack">
      {@render lines()}
      <div class="row">{#if reading}{@render stop('lc-stop')}{:else}<button class="btn" disabled={why !== null} title={why ?? undefined} onclick={read} data-testid="lc-read-again">{reads.length ? 'Read again' : 'Read the load cell'}</button>{/if}</div>
    </div>
  </details>
{/snippet}

{#snippet result()}
  <details><summary>The delay measured last</summary><pre class="out" data-testid="lc-result">{delay?.output.join('\n')}</pre></details>
{/snippet}

{#snippet measureButton(label: string, primary: boolean)}
  <AskButton {ask} key="delay" text={bedText(app, 'Measure the delay? The nozzle comes down and touches the bed several times. Nozzle cold and clean, bed clean.')} onyes={measure} askid="lc-ask" danger={false} class={primary ? 'btn primary big' : 'btn'} disabled={delayWhy !== null} title={delayWhy ?? undefined} aria-describedby={delayWhy && !passingWhy(delayWhy) ? `${uid}-why` : undefined} onclick={() => ask.arm('delay', [])} data-testid="lc-measure">{label}…</AskButton>
{/snippet}

{#snippet homeButton(axes: string[], label: string, cls: string)}
  <AskButton {ask} key="home" text={homeAsk(app, axes)} onyes={homeAnyway} askid="lc-ask-home" class={cls} disabled={why !== null} title={why ?? undefined} onclick={() => home(axes)} data-testid={axes.length || step === 4 ? 'lc-home-z' : 'lc-home'}>{label}</AskButton>
{/snippet}

<Steps titles={TITLES} current={step} running={measuring} done={[badRead ? 'failed' : reads.length ? null : false, allHomed || (measured && !rehomed) ? null : 'open', measured ? 'saved and in force' : null]}>
  {#if step < 4 && delay?.error && !measuring}<p class="banner warn" role="status" data-testid="lc-error">The delay was not measured: {delay.error}</p>{/if}
  {#if step === 1}
    {@render lines()}
    {#if why && !passingWhy(why)}<p class="muted" id={`${uid}-why`} data-testid="lc-why">{why}</p>{/if}
    <div class="row">
      {#if reading}{@render stop('lc-stop')}{:else}<button class="btn primary big" disabled={why !== null} title={why ?? undefined} onclick={read} data-testid="lc-read-first">{reads.length ? 'Read again' : 'Read the load cell'}</button>{/if}
      {@render homeButton([], badRead ? 'Home all anyway' : 'Skip: home all', 'btn')}
    </div>
  {:else if step === 2}
    <p>With a cold, clean nozzle and a clean bed: the nozzle finds the bed by touching it.</p>
    {#if why && !passingWhy(why)}<p class="muted" data-testid="lc-why">{why}</p>{/if}
    <div class="row">{@render homeButton([], pressed ? 'Home all…' : 'Home all', pressed ? 'btn big' : 'btn big primary')}</div>
    {#if measured}{@render result()}{/if}
    {@render check()}
  {:else if step === 3}
    {#if measuring}
      <p role="status" data-testid="lc-measuring">The nozzle touches the bed several times at two speeds. The result shows when it is done.</p>
      <div class="row">{@render stop('lc-stop-delay', HALT.label)}</div>
      <p class="muted" data-testid="lc-stop-after">{HALT.after}</p>
    {:else}
      <p>The reading arrives a little after the force it measures. Measuring that delay makes every height more exact. The nozzle touches the bed several times: have it cold and clean, and the bed clean.</p>
      {#if delayWhy && !passingWhy(delayWhy)}<p class="muted" id={`${uid}-why`} data-testid="lc-why">{delayWhy}</p>{/if}
      <div class="row">{@render measureButton('Measure the delay', !pressed)}</div>
      {@render check()}
    {/if}
  {:else}
    <pre class="out" data-testid="lc-result">{delay?.output.join('\n')}</pre>
    {#if homed?.z}
      <p data-testid="lc-done">Done: Z is homed with the delay in force.</p>
      {#if delayWhy && !passingWhy(delayWhy)}<p class="muted" id={`${uid}-why`} data-testid="lc-why">{delayWhy}</p>{/if}
      <p class="muted">Measuring again touches the bed several times: nozzle cold and clean, bed clean.</p>
      <div class="row">{@render measureButton('Measure again', false)}</div>
    {:else}
      <p>The delay changed, so Z is no longer homed.</p>
      {#if why && !passingWhy(why)}<p class="muted" data-testid="lc-why">{why}</p>{/if}
      <div class="row">{@render homeButton(homed?.x && homed.y ? ['z'] : [], `${homed?.x && homed.y ? 'Home Z' : 'Home all'}${pressed ? '…' : ''}`, pressed ? 'btn big' : 'btn big primary')}</div>
    {/if}
    {@render check()}
  {/if}
</Steps>
