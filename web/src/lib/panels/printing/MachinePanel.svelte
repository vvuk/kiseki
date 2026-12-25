<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Machine. Basic: the
  // daemon's summary and session in words, each device with its board
  // and link, the homed axes (and the motors' release after a fault), and
  // the actions grouped by intent, each with a line saying what it does:
  // Recover (the main action while faulted), Reconnect and Reload config
  // (both end the session: they ask first unless the settings say not
  // to), and under "More" Abort, Clear queue (both ask too) and Skip
  // dwell. Advanced: the config file and its messages, the daemon's
  // version, instance and uptime, the queue, each device's clock and
  // link counters, the steppers. The position, homing, motors and fans
  // are Toolhead's, Live tune's and Fans and outputs' (no control is
  // here twice on the Dashboard). Also the top bar's state popover (the
  // basic view, `popover` option).
  import { onDestroy } from 'svelte';
  import RotateCcwIcon from '@lucide/svelte/icons/rotate-ccw';
  import PlugIcon from '@lucide/svelte/icons/plug-zap';
  import FileCogIcon from '@lucide/svelte/icons/file-cog';
  import { machineReasons, stateWhy, type MachineReasons } from '../../control/controls';
  import { dash, fmt } from '../../monitor/format';
  import { prefs } from '../../shell/prefs.svelte';
  import { summaryWords, timeLeft } from '../../shell/status';
  import Aside from '../Aside.svelte';
  import AskButton from '../../control/AskButton.svelte';
  import { Ask } from '../../control/ask.svelte';
  import LockLine from './LockLine.svelte';
  import type { PanelProps } from '../types';
  import type { ConfigObj, DaemonObj, DeviceObj, MachineObj, Method, StepperObj, Summary, ToolheadObj } from '../../api/types';

  let { app, objs, view, options }: PanelProps = $props();
  const uid = $props.id();

  const daemon = $derived(objs.get<DaemonObj>('daemon'));
  const config = $derived(objs.get<ConfigObj>('config'));
  const machine = $derived.by(() => {
    const m = objs.get<MachineObj>('machine');
    return m?.state != null ? m : null;
  });
  const homed = $derived(objs.get<ToolheadObj>('toolhead')?.homed ?? null);
  const devices = $derived(objs.members<DeviceObj>('devices'));
  const steppers = $derived(objs.members<StepperObj>('steppers'));
  const summary = $derived<Summary | null>(daemon?.summary ?? null);
  const blocked = $derived(stateWhy(app));
  const why = $derived<MachineReasons>(machineReasons(blocked, summary, daemon?.queue_running, daemon?.queue_pending));
  const lockId = $derived(`${uid}-lock`);
  const words = $derived(summary ? summaryWords(summary) : null);
  const TONE = { ok: 'var(--state-idle)', busy: 'var(--state-busy)', warn: 'var(--state-warn)', fault: 'var(--state-fault)', off: 'var(--state-off)' };
  const SESSION: Record<string, string> = { none: 'no session', connecting: 'bringing the devices up', up: 'session up', closing: 'closing the session' };
  const inPopover = $derived(options.popover === true);
  // The machine is busy with one operation (a job, a homing): its values,
  // the homed axes and the devices' links among them, are from before it.
  // Shown dimmed and said so, never as current fact.
  const old = $derived(machine != null && machine.age_s >= 1);

  // What an abort does (`Machine::abort` and the `machine.abort` /
  // `heater.calibrate` docs): every case it ends; the main ones are in
  // its line on the panel.
  const ABORT_ASKS =
    'Abort the running command? A move, homing or probe under way stops and faults the machine (homing lost); a heat wait (M109/M190) ends with every heater set to 0; a heater calibration ends with its heater off; a dwell with nothing moving ends (motion queued behind it is dropped); waiting commands stay queued. The emergency stop is the reliable stop.';
  // The actions: what each does, in one line, and whether it asks first.
  type Act = { key: keyof MachineReasons; method: Method; label: string; does: string; asks: string | null };
  const RECOVER: Act = { key: 'recover', method: 'machine.recover', label: 'Recover', does: 'Clears the fault once its cause is fixed; homing is needed again.', asks: null };
  const RECONNECT: Act = {
    key: 'reconnect',
    method: 'session.reconnect',
    label: 'Reconnect',
    does: 'Ends the session (heaters off, motors released, homing lost) and brings the devices up again.',
    asks: 'Reconnect? The session ends: heaters off, motors released, homing lost; then the devices come up again.',
  };
  const RELOAD: Act = {
    key: 'reload',
    method: 'config.reload',
    label: 'Reload config',
    does: 'Reads the config file again. If it changed, the session restarts: heaters off, motors released, homing lost.',
    asks: 'Reload the config? If the file changed, the session ends (heaters off, motors released, homing lost) and comes up with the new config; if it has errors, nothing changes.',
  };
  const MORE: Act[] = [
    {
      key: 'abort',
      method: 'machine.abort',
      label: 'Abort',
      does: 'Ends the running command. A move, homing or probe faults the machine (homing lost); a heat wait sets every heater to 0. Not the emergency stop.',
      asks: ABORT_ASKS,
    },
    {
      key: 'clear',
      method: 'queue.clear',
      label: 'Clear queue',
      does: 'Drops the commands waiting behind the running one; it goes on.',
      asks: 'Drop every waiting command? Each is answered cancelled; the running one goes on.',
    },
    { key: 'skip', method: 'machine.skip_dwell', label: 'Skip dwell', does: 'Ends a dwell (G4) being waited out; heat waits are not ended.', asks: null },
  ];

  // The action asked about, by key; its target is the machine itself,
  // so it is withdrawn when the action is no longer possible.
  // This copy's own (the popover's copy asks on its own).
  const ask = new Ask<null>((k) => why[k as Act['key']] === null);
  /** When each action that does not ask was last sent (ms; not state). */
  const lastSent: Record<string, number> = {};
  /** A repeat of an action that does not ask within this long (a double
   *  click on Skip dwell) is ignored. */
  const REPEAT_MS = 500;
  /** The first press: arms the action (when it asks), else sends. */
  function act(a: Act) {
    if (why[a.key] !== null) return;
    if (a.asks && prefs.confirm('machine')) {
      ask.arm(a.key, null);
      return;
    }
    const now = Date.now();
    if (now - (lastSent[a.key] ?? -Infinity) < REPEAT_MS) return;
    lastSent[a.key] = now;
    void app.run(a.method, {});
  }
  /** The confirming press: the only one that sends an asked action. */
  function confirm(a: Act) {
    if (why[a.key] !== null || !ask.take(a.key)) return;
    void app.run(a.method, {});
  }

  // Uptime: the wall clock against the daemon's start (none under a
  // virtual clock).
  let now = $state(Date.now() / 1000);
  const t = setInterval(() => (now = Date.now() / 1000), 15_000);
  onDestroy(() => clearInterval(t));
  const up = $derived(daemon?.started_wall != null ? timeLeft(now - daemon.started_wall) : null);
  const kb = (b: number | null | undefined) => (b == null ? dash : b < 1024 * 1024 ? `${Math.round(b / 1024)} KiB` : `${(b / 1024 / 1024).toFixed(1)} MiB`);
</script>

{#snippet action(a: Act, primary = false)}
  <div class="act" data-testid={`act-${a.key}`}>
    <AskButton
      {ask}
      key={a.key}
      text={a.asks ?? ''}
      onyes={() => confirm(a)}
      askid={`ask-${a.key}`}
      class={primary ? 'btn sm primary' : 'btn sm'}
      disabled={why[a.key] !== null || app.isBusy(a.method)}
      aria-describedby={why[a.key] ? (blocked ? lockId : `${uid}-${a.key}`) : `${uid}-${a.key}-does`}
      title={why[a.key] ?? a.does}
      onclick={() => act(a)}
      data-testid={`machine-${a.key}`}
    >
      {#if a.key === 'recover'}<RotateCcwIcon aria-hidden="true" />{:else if a.key === 'reconnect'}<PlugIcon aria-hidden="true" />{:else if a.key === 'reload'}<FileCogIcon aria-hidden="true" />{/if}{a.label}{a.asks && prefs.confirm('machine') ? '…' : ''}
    </AskButton>
    <!-- Disabled: the reason takes the explanation's place (in the title
         then), so the panel does not grow when a job starts. -->
    {#if why[a.key] && !blocked}
      <span class="why" id={`${uid}-${a.key}`} title={a.does} data-testid={`why-${a.key}`}>{why[a.key]}</span>
    {:else}
      <span class="does" class:asks={a.asks !== null} id={`${uid}-${a.key}-does`}>{a.does}</span>
    {/if}
  </div>
{/snippet}

<Aside>
  {#if machine && machine.age_s >= 1}<span title="The machine is busy with one operation; these values are from before it">values {fmt(machine.age_s, 0, 's')} old</span>{/if}
</Aside>

<div class="pp mach" class:pop={inPopover}>
  <div class="head">
    {#if words}
      <span class="pp-chip" style:--c={TONE[words[1]]} data-testid="machine-summary">{words[0]}</span>
    {:else}
      <span class="pp-chip" data-testid="machine-summary">{blocked ? 'State not live' : 'No state'}</span>
    {/if}
    <span class="hint">{daemon ? SESSION[daemon.session] ?? daemon.session : ''}{daemon?.queue_running ? ` · running ${daemon.queue_running}` : ''}{daemon?.queue_pending ? ` · ${daemon.queue_pending} waiting` : ''}</span>
  </div>
  {#if summary === 'faulted' && machine?.reason}<p class="fault" data-testid="machine-reason">{machine.reason}{machine.fault_released ? ' · motors released' : machine.release_in_s != null ? ` · motors released in ${timeLeft(machine.release_in_s) ?? dash}` : ''}</p>{/if}

  {#if summary !== 'faulted' && machine?.idle_release_in_s != null}<p class="hint" data-testid="machine-idle" title="The printer config's idle-timeout: any command restarts it">Idle: motors released, heaters and fans off in {timeLeft(machine.idle_release_in_s) ?? dash}</p>{/if}

  <LockLine reason={blocked} id={lockId} testid="machine-lock" />
  {#if old}<p class="hint" data-testid="machine-old">Devices and homed axes: from before the operation under way ({fmt(machine?.age_s, 0, 's')} ago).</p>{/if}

  {#if devices.length}
    <ul class="devs" class:old aria-label="Devices" data-testid="machine-devices">
      {#each devices as { name, value: d } (name)}
        <li class:down={d.link_failed != null} data-testid={`device-${name}`}>
          <i class="dot" aria-hidden="true"></i>
          <span class="dn">{name}</span>
          <span class="board">{d.board}</span>
          <span class="grow"></span>
          <span class="link" title={d.link_failed ?? 'The link works'}>{d.link_failed ? `link failed: ${d.link_failed}` : d.drivers_unreleased ? 'releasing drivers' : 'link up'}</span>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="hint">{summary === 'connecting' ? 'Bring-up is running.' : 'No devices reported.'}</p>
  {/if}

  <div class="homed" class:old data-testid="machine-homed">
    <span class="lbl">Homed</span>
    {#each ['x', 'y', 'z'] as const as a (a)}
      <span class="ax" class:on={homed?.[a] === true} title={homed ? (homed[a] ? `${a.toUpperCase()} is homed` : `${a.toUpperCase()} is not homed`) : 'No toolhead'}>{a.toUpperCase()}</span>
    {/each}
    <span class="hint">{homed ? (homed.x && homed.y && homed.z ? 'all axes' : !homed.x && !homed.y && !homed.z ? 'none' : '') : machine ? '' : 'no machine'}</span>
  </div>

  <div class="acts">
    {@render action(RECOVER, summary === 'faulted')}
    {@render action(RECONNECT)}
    {#if !inPopover}{@render action(RELOAD)}{/if}
  </div>

  {#if !inPopover}
    <details class="more" data-testid="machine-more">
      <summary>More: abort, clear queue, skip dwell</summary>
      <div class="acts">
        {#each MORE as a (a.key)}{@render action(a)}{/each}
      </div>
    </details>
  {/if}

  {#if view === 'advanced' && !inPopover}
    <div class="sect">
      <span class="lbl">Config</span>
      <dl class="kv">
        <div><dt>File</dt><dd title={config?.file ?? ''}>{config?.file ?? dash}</dd></div>
        <div><dt>Loaded</dt><dd>{config ? (config.ok ? 'yes' : 'no: errors below') : dash}</dd></div>
      </dl>
      {#if config?.errors.length}
        <ul class="msgs" data-testid="machine-config-errors">
          {#each config.errors as e, i (i)}<li class:bad={!config.ok}>{e}</li>{/each}
        </ul>
      {/if}
    </div>
    <div class="sect">
      <span class="lbl">Daemon</span>
      <dl class="kv">
        <div><dt>Version</dt><dd>{daemon?.version ?? dash}</dd></div>
        <div><dt>Instance</dt><dd>{daemon?.instance ?? dash}</dd></div>
        <div><dt>Up</dt><dd>{up ?? (daemon ? 'not known (virtual clock)' : dash)}</dd></div>
        <div><dt>Queue</dt><dd>{daemon ? `${daemon.queue_running ?? 'nothing'} running · ${daemon.queue_pending} waiting` : dash}</dd></div>
        <div><dt>Emergency stop latched</dt><dd>{daemon ? (daemon.estop_latched ? 'yes' : 'no') : dash}</dd></div>
        {#if daemon?.last_error}<div><dt>Last error</dt><dd title={daemon.last_error}>{daemon.last_error}</dd></div>{/if}
      </dl>
    </div>
    {#if devices.length}
      <div class="sect">
        <span class="lbl">Devices: clock and link</span>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="scroll-cue" role="region" tabindex="0" aria-label="Devices">
          <table class="tbl" data-testid="machine-device-table">
            <thead><tr><th>Device</th><th>Image</th><th class="r">Clock ppm</th><th class="r">± µs</th><th class="r">Samples</th><th class="r">Sent</th><th class="r">Received</th></tr></thead>
            <tbody>
              {#each devices as { name, value: d } (name)}
                <tr>
                  <td>{name}</td>
                  <td class="m">{d.image_id ?? dash}</td>
                  <td class="m r live">{fmt(d.clock_ppm, 2)}</td>
                  <td class="m r live">{fmt(d.clock_uncertainty_us, 1)}</td>
                  <td class="m r live">{d.clock_samples ?? dash}</td>
                  <td class="m r live wide">{d.link ? `${d.link.sent_messages} · ${kb(d.link.sent_bytes)}` : dash}</td>
                  <td class="m r live wide">{d.link ? `${d.link.received_messages} · ${kb(d.link.received_bytes)}` : dash}</td>
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}
    {#if steppers.length}
      <div class="sect">
        <span class="lbl">Steppers</span>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="scroll-cue" role="region" tabindex="0" aria-label="Steppers">
          <table class="tbl" data-testid="machine-steppers">
            <thead><tr><th>Stepper</th><th>Device</th><th class="r">Index</th><th class="r">Microsteps</th><th class="r">Position</th></tr></thead>
            <tbody>
              {#each steppers as { name, value: st } (name)}
                <tr><td>{name}</td><td>{st.device ?? dash}</td><td class="m r">{st.index ?? dash}</td><td class="m r">{st.usteps ?? dash}</td><td class="m r live">{fmt(st.mm, 3, 'mm')}</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}
  {/if}
</div>

<style>
  .mach {
    gap: var(--s2);
    overflow-y: auto;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    flex-wrap: wrap;
  }
  .fault {
    font-size: var(--f-sm);
    color: var(--fault);
    overflow-wrap: anywhere;
  }
  .devs {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .devs li {
    display: flex;
    align-items: baseline;
    gap: 8px;
    padding: 5px 0;
    border-bottom: 1px solid var(--grid);
    min-width: 0;
  }
  .devs li:last-child {
    border-bottom: 0;
  }
  .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--state-idle);
    flex: none;
    align-self: center;
  }
  .down .dot {
    background: var(--fault);
  }
  .dn {
    font-weight: 600;
    font-size: 14px;
  }
  .board {
    font-size: var(--f-sm);
    color: var(--text-3);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .grow {
    flex: 1 1 auto;
  }
  .link {
    font: 12px var(--mono);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
    min-width: 0;
  }
  .down .link {
    color: var(--fault);
  }
  .homed {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .homed .lbl {
    margin-right: 4px;
  }
  .ax {
    width: 24px;
    height: 22px;
    display: inline-flex;
    align-items: center;
    justify-content: center;
    border-radius: 6px;
    font: 600 12px var(--mono);
    border: 1px dashed var(--border);
    color: var(--text-3);
  }
  .ax.on {
    border: 1px solid color-mix(in srgb, var(--state-idle) 60%, transparent);
    background: color-mix(in srgb, var(--state-idle) 14%, transparent);
    color: color-mix(in srgb, var(--state-idle) var(--tone-ink), var(--text));
  }
  /* From before the operation under way: set apart without losing
     contrast. */
  .old {
    font-style: italic;
    border-left: 2px dashed var(--border);
    padding-left: 6px;
  }
  .acts {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .act {
    display: grid;
    grid-template-columns: 9.5rem minmax(0, 1fr);
    column-gap: 10px;
    align-items: center;
  }
  .act :global(.btn) {
    justify-content: flex-start;
  }
  .does {
    font-size: var(--f-sm);
    color: var(--text-2);
    line-height: 1.3;
  }
  .why {
    font-size: var(--f-sm);
    color: var(--text-3);
    font-style: italic;
    line-height: 1.3;
  }
  .more summary {
    cursor: pointer;
    font-size: var(--f-sm);
    color: var(--text-2);
    padding: 4px 0;
  }
  .more[open] summary {
    margin-bottom: 6px;
  }
  .msgs {
    margin: 0;
    padding-left: 1.2em;
    font-size: var(--f-sm);
    color: var(--warn);
  }
  .msgs .bad {
    color: var(--fault);
  }
  .tbl {
    border-collapse: collapse;
    width: 100%;
    font-size: var(--f-sm);
  }
  .tbl th {
    text-align: left;
    font-weight: 500;
    color: var(--text-3);
    padding: 0 8px 4px 0;
    white-space: nowrap;
  }
  .tbl td {
    padding: 3px 8px 3px 0;
    border-top: 1px solid var(--grid);
    white-space: nowrap;
  }
  .tbl .r {
    text-align: right;
  }
  /* Room for the widest usual value: a number that gains a digit does not
     move the columns. */
  .tbl .live {
    min-width: calc(11ch + 8px);
  }
  .tbl .wide {
    min-width: calc(20ch + 8px);
  }
  @container panel (max-width: 400px) {
    .act {
      grid-template-columns: minmax(0, 1fr);
      row-gap: 2px;
    }
    .board {
      display: none;
    }
    /* Narrow: the explanation stays in the button's title and its
       description; a reason why it is disabled stays in sight, and what an
       asking action ends. */
    .does:not(.asks) {
      display: none;
    }
  }
</style>
