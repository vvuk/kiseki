<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import Panel from '../lib/monitor/Panel.svelte';
  import Objects from '../lib/control/Objects.svelte';
  import Macros from '../lib/control/Macros.svelte';
  import FactorControls from '../lib/control/FactorControls.svelte';
  import { E_STEPS, JOG_STEPS, allOffBlocked, enabled, fanPercent } from '../lib/control/controls';
  import { clock, dash, fmt, pct } from '../lib/monitor/format';
  import { ControlView } from '../lib/control/view.svelte';
  import type { ConfigObj, DaemonObj, EddyCalibrationObj, FanObj, GcodeOffsetObj, HeaterObj, JobReportObj, MachineObj, Summary, ToolheadObj } from '../lib/api/types';

  const view = new ControlView();
  onMount(() => view.start());
  onDestroy(() => view.stop());

  const o = $derived(view.objs);
  const daemon = $derived(o.get<DaemonObj>('daemon'));
  const config = $derived(o.get<ConfigObj>('config'));
  // The machine's fields are null while no machine is up.
  const machine = $derived.by(() => {
    const m = o.get<MachineObj>('machine');
    return m?.state != null ? m : null;
  });
  const toolhead = $derived(o.get<ToolheadObj>('toolhead'));
  const heaters = $derived(o.members<HeaterObj>('heaters'));
  const fans = $derived(o.members<FanObj>('fans'));
  const offset = $derived(o.get<GcodeOffsetObj>('gcode_offset'));
  const lastJob = $derived(o.get<JobReportObj>('last_job')?.status ?? null);
  const pos = $derived(toolhead ? [toolhead.live_position.x, toolhead.live_position.y, toolhead.live_position.z] : [null, null, null]);
  const summary = $derived<Summary | null>(daemon?.summary ?? null);
  const open = $derived(view.link === 'open' && !view.problem);
  const idle = $derived(open && summary === 'idle');
  // What the daemon state enables (the daemon still decides; a refusal is
  // shown in the banner).
  const en = $derived(enabled(open ? summary : null));
  // "All heaters off": only while idle (user decision 2026-12-07); why not.
  const allOffWhy = $derived(allOffBlocked(open ? summary : null, daemon?.queue_running, o.get<EddyCalibrationObj>('eddy_calibration')?.session != null));
  const homedAxes = $derived(toolhead?.homed ?? { x: false, y: false, z: false });
  // One jog at a time: fast clicks would queue jogs that keep running
  // after the user stops.
  const jogging = $derived(view.isBusy('machine.jog'));
  let step = $state<number>(10);
  let eStep = $state<number>(5);
  // Heater target entry per heater (blank: none typed yet).
  let targets = $state<Record<string, number | null>>({});
  function setTarget(name: string) {
    const t = targets[name];
    if (t == null) return;
    void view.setTarget(name, t);
  }
  async function fanInput(name: string, duty: number | null | undefined, e: Event) {
    const input = e.currentTarget as HTMLInputElement;
    const r = await view.setFan(name, Number(input.value) / 100);
    // Refused: back to the duty the fan has (the slider is not bound, so
    // nothing else would move it until the duty changes).
    if (r === null) input.value = String(fanPercent(duty));
  }
  const job = $derived(view.job);
  // X/Y offset entry (blank: that axis stays).
  let offX = $state<number | null>(null);
  let offY = $state<number | null>(null);
  const tone = $derived(
    summary === null
      ? 'muted'
      : summary === 'faulted' || summary === 'config-error'
        ? 'fault'
        : summary === 'idle' || summary === 'printing'
          ? 'ok'
          : 'warn',
  );
  const conn = $derived(
    view.link === 'open'
      ? { label: 'connected', tone: 'ok' }
      : view.link === 'connecting'
        ? { label: 'connecting', tone: 'muted' }
        : { label: `daemon away (attempt ${view.attempt})`, tone: 'warn' },
  );
  const events = $derived(view.events.slice(-100).reverse());
  const axes = ['X', 'Y', 'Z'];

  let line = $state('');
  let log = $state<HTMLOListElement | null>(null);
  let picker = $state<HTMLInputElement | null>(null);

  function pick() {
    const f = picker?.files?.[0];
    if (!f) return;
    const exists = view.files.some((x) => x.name === f.name);
    if (!exists || confirm(`Replace ${f.name} in the daemon's G-code directory?`)) void view.upload(f, f.name);
    if (picker) picker.value = '';
  }
  $effect(() => {
    void view.console.length;
    if (log) log.scrollTop = log.scrollHeight;
  });

  function submit(e: SubmitEvent) {
    e.preventDefault();
    const text = line;
    line = '';
    void view.send(text);
  }
</script>

<div class="status">
  <div class="who">
    <h1>{view.hello?.printer ?? 'Kiseki'}</h1>
    <span class="chip {tone}" title="The daemon's state">{summary ?? 'no state yet'}</span>
    {#if machine}<span class="chip">{machine.state}</span>{/if}
    <span class="chip {conn.tone}">{conn.label}</span>
    {#if !view.live}<span class="chip warn" role="status" title={view.staleWhy ?? ''}>values not live</span>{/if}
  </div>
  <button class="stop" disabled={view.link !== 'open'} onclick={() => view.run('estop', {})} title="Heaters off, every device halted; the motors stay enabled">
    Emergency stop
  </button>
</div>

{#if view.problem}
  <p class="banner" role="alert">{view.problem}</p>
{:else if view.link === 'reconnecting'}
  <p class="banner warn" role="status">
    The daemon does not answer at this address. This page talks to <code>ks-printer</code> on the port that served it.
  </p>
{/if}
{#if summary === 'faulted'}
  <p class="banner" role="alert">
    Faulted: {machine?.reason ?? 'no reason given'}. Heaters are off and every device is halted.
    {#if machine?.release_in_s != null}The motors are released in {clock(machine.release_in_s)}.{/if}
    {#if machine?.fault_released}The motors are released.{/if}
    Nothing recovers by itself: fix the cause, then Recover.
  </p>
{/if}
{#if config && !config.ok}
  <div class="banner" role="alert">
    The config does not load ({config.file}):
    <ul>{#each config.errors as e, i (i)}<li>{e}</li>{/each}</ul>
  </div>
{/if}
{#if daemon?.last_error}<p class="banner warn" role="status">{daemon.last_error}</p>{/if}
{#if view.failure}<p class="banner warn" role="status">{view.failure}</p>{/if}

<div class="grid">
  <Panel title="Machine" span={5}>
    {#snippet aside()}
      {#if daemon?.queue_running}<span>running {daemon.queue_running}{daemon.queue_pending ? `, ${daemon.queue_pending} waiting` : ''}</span>{/if}
      {#if machine && machine.age_s >= 1}<span title="The machine is busy with one operation; these values are from before it">values {fmt(machine.age_s, 0, 's')} old</span>{/if}
    {/snippet}
    {#if machine}
      <dl class="pos">
        {#each axes as a, i (a)}
          <div>
            <dt>{a}</dt>
            <dd class="num">{pos[i] == null ? 'not homed' : fmt(pos[i], 2, 'mm')}</dd>
          </div>
        {/each}
      </dl>
      <table>
        <thead><tr><th>Heater</th><th class="num">Now</th><th class="num">Target</th><th class="num">Power</th><th>Set</th></tr></thead>
        <tbody>
          {#each heaters as { name, value: h } (name)}
            <tr>
              <td>{name}</td>
              <td class="num">{fmt(h.temp, 1, '°C')}</td>
              <td class="num">{h.target != null && h.target > 0 ? fmt(h.target, 0, '°C') : 'off'}</td>
              <td class="num">{pct(h.duty ?? 0)}</td>
              <td class="set">
                <form onsubmit={(e) => (e.preventDefault(), setTarget(name))}>
                  <input
                    class="target"
                    type="number"
                    min="0"
                    max={h.max_target ?? undefined}
                    step="1"
                    bind:value={targets[name]}
                    aria-label={`${name} target, °C`}
                    title={h.max_target != null ? `0 to ${h.max_target} °C` : ''}
                    disabled={!en.heat}
                  />
                  <button type="submit" disabled={!en.heat || targets[name] == null || view.isBusy('heater.set_target')}>Set</button>
                  <button type="button" disabled={!en.heat || view.isBusy('heater.set_target')} onclick={() => view.setTarget(name, 0)}>Off</button>
                </form>
              </td>
            </tr>
          {/each}
          {#each fans as { name, value: f } (name)}
            <tr>
              <td>fan {name}</td>
              <td class="num">{pct(f.duty ?? 0)}</td>
              <td class="muted" title={f.forced ? `${f.heater ? `held on by heater ${f.heater}` : 'held on by the device'} while hot; set: ${pct(f.set_duty ?? 0)}` : ''}>{#if f.forced}{f.heater ?? 'held'}{/if}</td>
              <td></td>
              <td class="set">
                {#if f.rule}
                  <span class="muted" title="Set by its config rule, not by hand">{f.rule}</span>
                {:else}
                  <input
                    type="range"
                    min="0"
                    max="100"
                    step="5"
                    value={fanPercent(f.duty)}
                    onchange={(e) => fanInput(name, f.duty, e)}
                    aria-label={`fan ${name} duty, %`}
                    disabled={!en.heat}
                  />
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
      <div class="row">
        <button
          title={allOffWhy ?? "Every heater's target 0 (only while the printer is idle; the emergency stop is the safety stop)"}
          disabled={allOffWhy !== null || view.isBusy('heater.off_all')}
          onclick={() => view.allHeatersOff()}>All heaters off</button
        >
      </div>
    {:else}
      <p class="empty">{summary === 'connecting' ? 'Bring-up is running.' : 'No machine.'}</p>
    {/if}
    <div class="row">
      <button disabled={!idle || view.isBusy('machine.enable')} onclick={() => view.run('machine.enable', {})}>Enable motors</button>
      <button disabled={!en.move || view.isBusy('machine.home')} onclick={() => view.home([])}>Home all</button>
      {#each ['x', 'y', 'z'] as const as a (a)}
        <button disabled={!en.move || view.isBusy('machine.home')} onclick={() => view.home([a])}>Home {a.toUpperCase()}</button>
      {/each}
      <button disabled={!idle || view.isBusy('machine.disable')} onclick={() => view.run('machine.disable', {})}>Release motors</button>
      <button class:primary={summary === 'faulted'} disabled={!open || (summary !== 'faulted' && summary !== 'idle') || view.isBusy('machine.recover')} onclick={() => view.run('machine.recover', {})}>Recover</button>
      <button title="End the session (motors released, heaters off) and bring the machine up again" disabled={!open || !['no-device', 'idle', 'faulted', 'shutdown'].includes(summary ?? '') || view.isBusy('session.reconnect')} onclick={() => view.run('session.reconnect', {})}>Reconnect</button>
      <button title="Ask the running console or typed command to end (no latch; motion faults the machine; emergency stop is the reliable stop)" disabled={!open || !daemon?.queue_running || summary === 'printing' || summary === 'paused'} onclick={() => confirm('Ask the running command to end? A move or homing in progress faults the machine (homing lost, no latch). Not guaranteed: a dwell does not end. Emergency stop is the reliable stop.') && view.run('machine.abort', {})}>Abort</button>
      <button title="Load the config file again; if it changed, the session is ended (motors released, heaters off) and brought up with it" disabled={!open || !['config-error', 'no-device', 'idle', 'faulted', 'shutdown'].includes(summary ?? '') || view.isBusy('config.reload')} onclick={() => confirm('Load the config file again? If it changed, the session ends: heaters off, motors released, homing lost.') && view.run('config.reload', {})}>Reload config</button>
    </div>
  </Panel>

  <Panel title="Job" span={7}>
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
      <p class="muted">No job. Start one from the files below.</p>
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
      <button disabled={!open || job?.state !== 'running'} onclick={() => view.run('job.pause', {})}>Pause</button>
      <button disabled={!open || (job?.state !== 'paused' && job?.state !== 'pausing')} onclick={() => view.run('job.resume', {})}>Resume</button>
      <button disabled={!open || !job} onclick={() => view.run('job.cancel', {})}>Cancel</button>
    </div>
    <FactorControls {view} enabled={en.heat} />
    <div class="row offset">
      <span title="Live G-code offset: applies at the next planned move, also while printing (one request per click, never re-sent)">
        G-code offset <span class="num">X {fmt(offset?.x, 3)} Y {fmt(offset?.y, 3)} Z {fmt(offset?.z, 3)}</span>
      </span>
    </div>
    <div class="row">
      Z
      {#each [-0.05, -0.01, 0.01, 0.05] as mm (mm)}
        <button disabled={!open || view.isBusy('gcode_offset.adjust')} onclick={() => view.adjustOffset('z', mm)}>{mm > 0 ? '+' : ''}{mm}</button>
      {/each}
      <label>X <input type="number" step="0.01" bind:value={offX} aria-label="X offset, mm" /></label>
      <label>Y <input type="number" step="0.01" bind:value={offY} aria-label="Y offset, mm" /></label>
      <button disabled={!open || view.isBusy('gcode_offset.set') || (offX == null && offY == null)} onclick={() => view.setOffsetXY(offX, offY)}>Set XY</button>
    </div>
  </Panel>

  <Objects {view} />

  <Panel title="Jog" span={5}>
    {#snippet aside()}<span title="Relative moves in machine coordinates (no G-code offset); homed axes, inside the limits">machine coordinates</span>{/snippet}
    <div class="row" role="radiogroup" aria-label="Jog step">
      Step
      {#each JOG_STEPS as s (s)}
        <label class="pick"><input type="radio" name="step" value={s} bind:group={step} /> {s} mm</label>
      {/each}
    </div>
    <div class="jog">
      <div class="pad">
        <button style:grid-area="yp" disabled={!en.move || jogging || !homedAxes.y} onclick={() => view.jog('y', step)}>Y+</button>
        <button style:grid-area="xm" disabled={!en.move || jogging || !homedAxes.x} onclick={() => view.jog('x', -step)}>X−</button>
        <button style:grid-area="xp" disabled={!en.move || jogging || !homedAxes.x} onclick={() => view.jog('x', step)}>X+</button>
        <button style:grid-area="ym" disabled={!en.move || jogging || !homedAxes.y} onclick={() => view.jog('y', -step)}>Y−</button>
      </div>
      <div class="col">
        <button disabled={!en.move || jogging || !homedAxes.z} onclick={() => view.jog('z', step)}>Z+</button>
        <button disabled={!en.move || jogging || !homedAxes.z} onclick={() => view.jog('z', -step)}>Z−</button>
      </div>
      <div class="col">
        <div class="row" role="radiogroup" aria-label="Extruder step">
          {#each E_STEPS as s (s)}
            <label class="pick"><input type="radio" name="estep" value={s} bind:group={eStep} /> {s}</label>
          {/each}
        </div>
        <button disabled={!en.move || jogging} title="Only when the hotend is hot enough" onclick={() => view.jog('e', eStep)}>Extrude {eStep} mm</button>
        <button disabled={!en.move || jogging} onclick={() => view.jog('e', -eStep)}>Retract {eStep} mm</button>
      </div>
    </div>
  </Panel>

  <Panel title="Files" span={7}>
    {#snippet aside()}{#if view.filesDir}<span title="The daemon's G-code directory">{view.filesDir}</span>{/if}{/snippet}
    {#if view.files.length}
      <ul class="files">
        {#each view.files as f (f.name)}
          {@const running = view.jobFile === f.name}
          <li>
            <span class="name">{f.name}</span>
            <span class="num size">{(f.size / 1024).toFixed(0)} KiB</span>
            <button class="primary" disabled={!en.print || view.isBusy('job.start')} onclick={() => view.run('job.start', { file: f.name })}>Print</button>
            <a class="button" href={view.downloadUrl(f.name)} download={f.name} title="Download it from the daemon">Download</a>
            <button disabled={!open || running || view.isBusy('files.delete')} title={running ? 'The running job prints this file' : 'Remove it from the daemon'} onclick={() => confirm(`Delete ${f.name}?`) && view.deleteFile(f.name)}>Delete</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="muted">No G-code files. Upload one, or copy it into the directory above.</p>
    {/if}
    <div class="row">
      <label class="grow">
        <span class="sr-only">Upload a G-code file</span>
        <input type="file" accept=".gcode,.gco,.g" bind:this={picker} onchange={pick} disabled={!open || view.uploading !== null} />
      </label>
      {#if view.uploading}<span class="muted">uploading {view.uploading}…</span>{/if}
      <button onclick={() => view.loadFiles()} disabled={!open}>Refresh</button>
    </div>
  </Panel>

  <Macros {view} enabled={en.macros} />

  <Panel title="Console" span={7}>
    {#snippet aside()}<span>{summary === 'printing' || summary === 'paused' ? 'given to the job: M104, M140, M105, M106, M107, M114, M220, M221, SET_FAN, SET_LED; heaters and fans at once' : 'one console for every client'}</span>{/snippet}
    <ol class="console" bind:this={log} aria-live="polite">
      {#each view.console as r (r.key)}
        <li class:other={!r.mine}>
          <span class="t num">{r.t_s == null ? dash : clock(r.t_s)}</span>
          <span class="body">
            <code class="in">{r.line}</code>
            {#each r.output as o, i (i)}<code class="out">{o}</code>{/each}
            {#if r.error}<code class="err">{r.error}</code>{/if}
            {#if r.truncated}<span class="cut">(truncated)</span>{/if}
          </span>
        </li>
      {:else}
        <li class="empty">Nothing sent yet. M17 enables the motors, G28 homes, M114 reports the position.</li>
      {/each}
    </ol>
    <form class="row" onsubmit={submit}>
      <label class="grow">
        <span class="sr-only">G-code line</span>
        <input bind:value={line} placeholder="G-code line" autocomplete="off" spellcheck="false" disabled={!open} />
      </label>
      <button class="primary" type="submit" disabled={!open || !line.trim()}>Send</button>
    </form>
  </Panel>

  <Panel title="Events" span={5}>
    {#snippet aside()}<span>{events.length}</span>{/snippet}
    {#if events.length}
      <ol class="events">
        {#each events as e (e.seq)}
          <li class={e.level}>
            <span class="t num">{clock(e.t_s)}</span>
            <span class="lvl">{e.level}</span>
            <span class="msg">{e.message}</span>
          </li>
        {/each}
      </ol>
    {:else}
      <p class="empty">No events yet: state changes, job changes, warnings and faults appear here.</p>
    {/if}
  </Panel>
</div>

<style>
  .status {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s3) var(--s4);
    flex-wrap: wrap;
    margin-bottom: var(--s4);
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
  }
  h1 {
    margin: 0;
    font-size: var(--f-xl);
    font-weight: 650;
    overflow-wrap: anywhere;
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
  .chip.fault {
    color: var(--fault);
    border-color: color-mix(in srgb, var(--fault) 50%, var(--border));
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
  .banner ul {
    margin: var(--s2) 0 0;
    padding-left: var(--s5);
    font-family: var(--mono);
    font-size: var(--f-sm);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(12, minmax(0, 1fr));
    gap: var(--s4);
    align-items: start;
  }
  button,
  input {
    font: inherit;
    color: var(--text);
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s3);
    min-height: 34px;
  }
  button {
    cursor: pointer;
    white-space: nowrap;
  }
  a.button {
    color: var(--text);
    border: 1px solid var(--border);
    border-radius: 6px;
    padding: 6px var(--s3);
    text-decoration: none;
    font-size: var(--f-sm);
  }
  a.button:hover {
    background: var(--surface-2);
  }
  .set form {
    display: flex;
    gap: var(--s1);
  }
  input.target {
    width: 6ch;
  }
  .pick {
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  .pick input {
    min-height: 0;
  }
  .jog {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s4);
    align-items: center;
    margin-top: var(--s3);
  }
  .pad {
    display: grid;
    grid-template-areas: '. yp .' 'xm . xp' '. ym .';
    gap: var(--s1);
  }
  .col {
    display: flex;
    flex-direction: column;
    gap: var(--s1);
  }
  button:hover:not(:disabled) {
    background: var(--surface-2);
  }
  button:disabled {
    color: var(--text-3);
    cursor: not-allowed;
  }
  button.primary:not(:disabled) {
    background: var(--accent);
    border-color: var(--accent);
    color: #fff;
  }
  .stop {
    background: var(--fault);
    border-color: var(--fault);
    color: #fff;
    font-weight: 650;
    padding: var(--s2) var(--s5);
    min-height: 44px;
  }
  .stop:hover:not(:disabled) {
    background: color-mix(in srgb, var(--fault) 85%, #000);
  }
  .stop:disabled {
    background: var(--surface-2);
    border-color: var(--border);
  }
  .row {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: center;
  }
  .grow {
    flex: 1 1 200px;
    min-width: 0;
    display: flex;
  }
  .grow > :not(.sr-only) {
    width: 100%;
  }
  input {
    font-family: var(--mono);
  }
  .pos {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--s2);
    margin: 0;
  }
  .pos div {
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
    font-size: var(--f-lg);
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--f-md);
  }
  th {
    text-align: left;
    font-weight: 500;
    font-size: var(--f-sm);
    color: var(--text-2);
  }
  th,
  td {
    padding: var(--s1) var(--s2) var(--s1) 0;
    border-bottom: 1px solid var(--grid);
  }
  th.num,
  td.num {
    text-align: right;
  }
  progress {
    width: 100%;
    height: 10px;
    accent-color: var(--accent);
  }
  .jobline,
  .stats,
  .reason,
  .empty {
    margin: 0;
  }
  .stats {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s4);
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .reason {
    color: var(--fault);
    font-size: var(--f-sm);
    overflow-wrap: anywhere;
  }
  .empty,
  .muted {
    color: var(--text-3);
    font-size: var(--f-sm);
  }
  .muted {
    margin: 0;
  }
  .files {
    list-style: none;
    margin: 0;
    padding: 0;
    max-height: 16rem;
    overflow-y: auto;
  }
  .files li {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: var(--s1) 0;
    border-bottom: 1px solid var(--line, transparent);
  }
  .files .name {
    flex: 1;
    overflow-wrap: anywhere;
  }
  .files .size {
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .console,
  .events {
    list-style: none;
    margin: 0;
    padding: 0;
    overflow-y: auto;
    font-size: var(--f-sm);
  }
  .console {
    height: 260px;
    background: var(--surface-2);
    border-radius: 6px;
    padding: var(--s2);
  }
  .events {
    max-height: 320px;
  }
  .console li,
  .events li {
    display: flex;
    gap: var(--s3);
    padding: 2px 0;
  }
  .t {
    color: var(--text-3);
    flex: none;
    min-width: 4ch;
    text-align: right;
  }
  .body {
    display: flex;
    flex-direction: column;
    min-width: 0;
  }
  code {
    font-family: var(--mono);
    overflow-wrap: anywhere;
    white-space: pre-wrap;
  }
  .in {
    color: var(--text);
  }
  .other .in {
    color: var(--text-2);
  }
  .out {
    color: var(--text-2);
  }
  .err {
    color: var(--fault);
  }
  .cut {
    color: var(--text-3);
  }
  .lvl {
    flex: none;
    min-width: 5ch;
    color: var(--text-2);
  }
  .events .warn .lvl {
    color: var(--warn);
  }
  .events .error .lvl,
  .events .error .msg {
    color: var(--fault);
  }
  .msg {
    overflow-wrap: anywhere;
  }
</style>
