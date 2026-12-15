<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Machine: position, heaters (target, off), fans, all heaters off, the
  // motors, homing, recover, reconnect, abort, reload config. Ported from
  // the control page as it was (stage 2 redesigns it).
  import FanSlider from '../../control/FanSlider.svelte';
  import { allOffBlocked, enabled } from '../../control/controls';
  import { Actions } from '../../control/actions';
  import { fmt, pct } from '../../monitor/format';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, EddyCalibrationObj, FanObj, HeaterObj, MachineObj, Summary, ToolheadObj } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  const act = $derived(new Actions(app));

  const o = $derived(objs);
  const daemon = $derived(o.get<DaemonObj>('daemon'));
  // The machine's fields are null while no machine is up.
  const machine = $derived.by(() => {
    const m = o.get<MachineObj>('machine');
    return m?.state != null ? m : null;
  });
  const toolhead = $derived(o.get<ToolheadObj>('toolhead'));
  const heaters = $derived(o.members<HeaterObj>('heaters'));
  const fans = $derived(o.members<FanObj>('fans'));
  const pos = $derived([toolhead?.live_position?.x ?? null, toolhead?.live_position?.y ?? null, toolhead?.live_position?.z ?? null]);
  const summary = $derived<Summary | null>(daemon?.summary ?? null);
  const open = $derived(app.link === 'open' && !app.problem);
  const idle = $derived(open && summary === 'idle');
  // What the daemon state enables (the daemon still decides; a refusal is
  // shown in the banner).
  const en = $derived(enabled(open ? summary : null));
  // "All heaters off": only while idle (user decision 2026-12-07); why not.
  const allOffWhy = $derived(allOffBlocked(open ? summary : null, daemon?.queue_running, o.get<EddyCalibrationObj>('calibration.eddy')?.session != null));
  const axes = ['X', 'Y', 'Z'];
  // Heater target entry per heater (blank: none typed yet).
  let targets = $state<Record<string, number | null>>({});
  function setTarget(name: string) {
    const t = targets[name];
    if (t == null) return;
    void act.setTarget(name, t);
  }
</script>

<Aside>
  {#if machine}<span class="chip" title="The machine's state">{machine.state}</span>{/if}
  {#if daemon?.queue_running}<span>running {daemon.queue_running}{daemon.queue_pending ? `, ${daemon.queue_pending} waiting` : ''}</span>{/if}
  {#if machine && machine.age_s >= 1}<span title="The machine is busy with one operation; these values are from before it">values {fmt(machine.age_s, 0, 's')} old</span>{/if}
</Aside>

<div class="cp">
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
      <thead><tr><th>Heater</th><th class="num">Now</th><th class="num">Target</th><th class="num power">Power</th><th>Set</th></tr></thead>
      <tbody>
        {#each heaters as { name, value: h } (name)}
          <tr>
            <td>{name}</td>
            <td class="num">{fmt(h.temp, 1, '°C')}</td>
            <td class="num">{h.target != null && h.target > 0 ? fmt(h.target, 0, '°C') : 'off'}</td>
            <td class="num power">{pct(h.duty ?? 0)}</td>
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
                <button type="submit" disabled={!en.heat || targets[name] == null || app.isBusy('heater.set_target')}>Set</button>
                <button type="button" disabled={!en.heat || app.isBusy('heater.set_target')} onclick={() => act.setTarget(name, 0)}>Off</button>
              </form>
            </td>
          </tr>
        {/each}
        {#each fans as { name, value: f } (name)}
          <tr>
            <td>fan {name}</td>
            <td class="num">{pct(f.duty ?? 0)}</td>
            <td class="muted" title={f.forced ? `${f.heater ? `held on by heater ${f.heater}` : 'held on by the device'} while hot; set: ${pct(f.set_duty ?? 0)}` : ''}>{#if f.forced}{f.heater ?? 'held'}{/if}</td>
            <td class="power"></td>
            <td class="set">
              <div class="own"><FanSlider {app} {name} fan={f} enabled={en.heat} /></div>
            </td>
          </tr>
        {/each}
      </tbody>
    </table>
    <div class="row">
      <button
        title={allOffWhy ?? "Every heater's target 0 (only while the printer is idle; the emergency stop is the safety stop)"}
        disabled={allOffWhy !== null || app.isBusy('heater.off_all')}
        onclick={() => act.allHeatersOff()}>All heaters off</button
      >
    </div>
  {:else}
    <p class="empty">{summary === 'connecting' ? 'Bring-up is running.' : 'No machine.'}</p>
  {/if}
  <div class="row">
    <button disabled={!idle || app.isBusy('machine.enable')} onclick={() => app.run('machine.enable', {})}>Enable motors</button>
    <button disabled={!en.move || app.isBusy('machine.home')} onclick={() => act.home([])}>Home all</button>
    {#each ['x', 'y', 'z'] as const as a (a)}
      <button disabled={!en.move || app.isBusy('machine.home')} onclick={() => act.home([a])}>Home {a.toUpperCase()}</button>
    {/each}
    <button disabled={!idle || app.isBusy('machine.disable')} onclick={() => app.run('machine.disable', {})}>Release motors</button>
    <button class:primary={summary === 'faulted'} disabled={!open || (summary !== 'faulted' && summary !== 'idle') || app.isBusy('machine.recover')} onclick={() => app.run('machine.recover', {})}>Recover</button>
    <button title="End the session (motors released, heaters off) and bring the machine up again" disabled={!open || !['no-device', 'idle', 'faulted', 'shutdown'].includes(summary ?? '') || app.isBusy('session.reconnect')} onclick={() => app.run('session.reconnect', {})}>Reconnect</button>
    <button title="Ask the running console or typed command to end (no latch; motion faults the machine; emergency stop is the reliable stop)" disabled={!open || !daemon?.queue_running || summary === 'printing' || summary === 'paused'} onclick={() => confirm('Ask the running command to end? A move or homing in progress faults the machine (homing lost, no latch). Not guaranteed: a dwell does not end. Emergency stop is the reliable stop.') && app.run('machine.abort', {})}>Abort</button>
    <button title="Load the config file again; if it changed, the session is ended (motors released, heaters off) and brought up with it" disabled={!open || !['config-error', 'no-device', 'idle', 'faulted', 'shutdown'].includes(summary ?? '') || app.isBusy('config.reload')} onclick={() => confirm('Load the config file again? If it changed, the session ends: heaters off, motors released, homing lost.') && app.run('config.reload', {})}>Reload config</button>
  </div>
</div>

<style>
  /* Narrow: the power column goes first. */
  @container panel (max-width: 380px) {
    .power {
      display: none;
    }
  }
</style>
