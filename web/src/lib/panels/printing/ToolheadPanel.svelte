<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Toolhead. Basic: X, Y,
  // Z with their homed marks, the jog pad (X/Y cross with home all in its
  // centre, the Z column with the bed's direction, the step), extrude and
  // retract. Moves are idle only: during a job, or otherwise blocked, the
  // pad is locked with the reason. One jog at a time, across panels (a
  // click while one runs sends nothing). Advanced: each axis's limits,
  // home per axis, enable and release the motors, the jog speed, the
  // extruder's length and speed with the hotend's rule, the endstops (read
  // on demand), the motors' position and the mesh correction. The first
  // line names the active toolhead (its config name and tool number) with
  // its heater's temperature, its part fan and its extruder's steppers,
  // all from the toolhead's relations.
  import HouseIcon from '@lucide/svelte/icons/house';
  import { E_STEPS, JOG_STEPS, fanPercent, jogWhy, reasons, stateWhy } from '../../control/controls';
  import { EXTRUDE_MAX_MM, EXTRUDE_SPEED_MAX, JOG_SPEED_MAX, firstWhy, parseNum, rangeText, type NumSpec } from '../../control/numbers';
  import { Actions } from '../../control/actions';
  import AskButton from '../../control/AskButton.svelte';
  import { Ask } from '../../control/ask.svelte';
  import BedRest from '../../control/BedRest.svelte';
  import { homingWhy } from '../../control/capabilities';
  import { homeAsk, homesZ } from '../../control/homing';
  import { dash, fmt } from '../../monitor/format';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { ConfigObj, DaemonObj, EndstopState, FanObj, HeaterObj, MachineObj, Summary, ToolheadObj } from '../../api/types';
  import LockLine from './LockLine.svelte';
  import LockMark from './LockMark.svelte';

  let { app, objs, view }: PanelProps = $props();
  // Element ids of this panel (two Toolhead panels never share one).
  const uid = $props.id();
  const act = $derived(new Actions(app));

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const why = $derived(reasons(stateWhy(app), summary));
  const toolhead = $derived(objs.get<ToolheadObj>('toolhead'));
  const homed = $derived(toolhead?.homed ?? null);
  const pos = $derived(toolhead?.live_position ?? null);
  const machine = $derived(objs.get<MachineObj>('machine'));
  const config = $derived(objs.get<ConfigObj>('config'));
  const axes = $derived(config?.axes ?? null);
  const hotend = $derived(toolhead?.heater ? objs.get<HeaterObj>(toolhead.heater) : null);
  const partFan = $derived(toolhead?.part_fan ? objs.get<FanObj>(toolhead.part_fan) : null);
  // A related object's config name (`heaters.melt` -> `melt`).
  const member = (id: string | null | undefined) => (id ? id.slice(id.indexOf('.') + 1) : null);
  const heaterName = $derived(member(toolhead?.heater));
  /** What extruding needs (the config's rule; the daemon refuses below it). */
  const hotText = $derived(`Needs ${heaterName ? `heater ${heaterName}` : 'the hotend'} at its min-extrude-temp or hotter${hotend ? `: now ${fmt(hotend.temp, 1, '°C')}` : ''}`);
  const jogging = $derived(app.isBusy('machine.jog'));
  const homing = $derived(app.isBusy('machine.home'));

  let step = $state<number>(1);
  let eLen = $state('5');
  let eSpeed = $state('');
  let speed = $state('');
  // The number fields (control/numbers.ts): a field that does not parse
  // or is out of range disables its buttons and says why; nothing is
  // replaced by a default.
  const LEN: NumSpec = { label: 'Extruder length', unit: 'mm', min: 0, minExclusive: true, max: EXTRUDE_MAX_MM, empty: 'required' };
  const ESPEED: NumSpec = { label: 'Filament speed', unit: 'mm/s', min: 0, minExclusive: true, max: EXTRUDE_SPEED_MAX, empty: null };
  const SPEED: NumSpec = { label: 'Jog speed', unit: 'mm/s', min: 0, minExclusive: true, max: JOG_SPEED_MAX, empty: null };
  const lenR = $derived(parseNum(eLen, LEN));
  const eSpeedR = $derived(parseNum(eSpeed, ESPEED));
  const speedR = $derived(parseNum(speed, SPEED));
  const eMm = $derived(lenR.ok ? lenR.value : null);
  const eFieldWhy = $derived(firstWhy(lenR, eSpeedR));
  const speedWhy = $derived(speedR.ok ? null : speedR.why);

  type Axis = 'x' | 'y' | 'z';
  const AXES: Axis[] = ['x', 'y', 'z'];
  const jw = (a: Axis | 'e') => jogWhy(why, a, homed) ?? (jogging ? 'A jog is running: one at a time' : null) ?? (homing ? 'Homing is running' : null) ?? (a === 'e' ? eFieldWhy : speedWhy);
  function jog(a: Axis, sign: 1 | -1) {
    if (!speedR.ok) return;
    void act.jog(a, sign * step, speedR.value);
  }
  function extrude(sign: 1 | -1) {
    if (eMm == null || eFieldWhy || !eSpeedR.ok) return;
    void act.jog('e', sign * eMm, eSpeedR.value);
  }
  // The visible reasons: the lock (moves refused), the axes not homed,
  // a field refused. Each disabled button points at the line that
  // explains it.
  const ids = $derived({ lock: `${uid}-lock`, homed: `${uid}-homed`, speed: `${uid}-speed-err`, e: `${uid}-e-err` });
  // An unhomed axis with no homing in the config cannot be homed: say so
  // instead of telling the user to home it.
  const homedLine = $derived.by(() => {
    if (why.move) return null;
    if (!homed) return 'No toolhead: the printer serves none';
    const noHoming = AXES.filter((a) => !homed[a] && homingWhy(config, a) !== null);
    const homable = AXES.filter((a) => !homed[a] && homingWhy(config, a) === null).map((a) => a.toUpperCase());
    const parts: string[] = [];
    if (homable.length) parts.push(`${homable.join(', ')} not homed: home ${homable.length > 1 ? 'them' : 'it'} to jog`);
    if (noHoming.length) parts.push(`${noHoming.map((a) => a.toUpperCase()).join(', ')} ${noHoming.length > 1 ? 'have' : 'has'} no homing in the config`);
    return parts.length ? parts.join('; ') : null;
  });
  function described(a: Axis | 'e'): string | undefined {
    if (why.move) return ids.lock;
    if (a !== 'e' && (!homed || !homed[a])) return ids.homed;
    if (a === 'e' && eFieldWhy) return ids.e;
    if (a !== 'e' && speedWhy) return ids.speed;
    return undefined;
  }
  // An axis the config gives no homing has no Home control (disabled, with why).
  const axisHomeWhy = (a: Axis) => homingWhy(config, a) ?? homeWhy;
  const homeWhy = $derived(why.move ?? (homing ? 'Homing is running' : null) ?? (jogging ? 'A jog is running' : null) ?? (app.isBusy('machine.force_move') ? 'Z is being lifted' : null));
  // Homing Z asks while the nozzle may rest on the bed (`App.onBed`).
  const pressed = $derived(app.onBed.text !== null);
  const ask = new Ask<Axis[]>((_, axes) => pressed && (axes.length ? axisHomeWhy(axes[0]) : homeWhy) === null);
  /** `from`: the button pressed (it is the one that confirms). */
  function home(axes: Axis[], from: string) {
    if (pressed && homesZ(axes)) ask.arm(from, axes);
    else void act.home(axes);
  }
  function homeAnyway() {
    const q = ask.key === null ? null : ask.take(ask.key);
    if (q) void act.home(q.target);
  }

  // The endstops, read on demand.
  let endstops = $state.raw<EndstopState[] | null>(null);
  async function readEndstops() {
    const r = await app.run('machine.endstops', {});
    if (r) endstops = r.endstops;
  }
  const lim = (a: Axis) => (axes ? `${fmt(axes[a].min, 0)} – ${fmt(axes[a].max, 0)}` : dash);
  const mesh = $derived(machine?.mesh_correction ?? null);
</script>

<Aside>
  <LockMark reason={why.move} testid="pad-lock" />
</Aside>

<div class="pp head">
  {#if toolhead?.name}
    <p class="hint thline" data-testid="th-name">
      <b>{toolhead.name}</b>{#if toolhead.tool != null}&nbsp;(T{toolhead.tool}){/if}
      {#if heaterName}<span data-testid="th-heater"> · {heaterName} {hotend ? fmt(hotend.temp, 1, '°C') : dash}</span>{/if}
      {#if toolhead.part_fan}<span data-testid="th-fan"> · fan {member(toolhead.part_fan)} {partFan ? `${fanPercent(partFan.duty)}%` : dash}</span>{/if}
      {#if toolhead.extruder_steppers?.length}<span data-testid="th-extruder"> · extruder {toolhead.extruder_steppers.map(member).join(', ')}</span>{/if}
    </p>
  {/if}
  <LockLine reason={why.move} id={ids.lock} testid="th-lock" />
  {#if homedLine}<p class="pp-lockline" id={ids.homed} data-testid="th-homed">{homedLine}</p>{/if}
  <BedRest {app} {objs} />
  <div class="pos">
    {#each AXES as a (a)}
      <div class="tile" data-testid={`pos-${a}`}>
        <div class="row">
          <span class="lbl grow">{a}</span>
          {#if view === 'advanced'}<span class="hm" class:on={homed?.[a]}>{homed?.[a] ? 'homed' : 'not homed'}</span>{/if}
          <i class="dot" class:on={homed?.[a]} title={homed?.[a] ? `${a.toUpperCase()} homed` : `${a.toUpperCase()} not homed`}></i>
        </div>
        <span class="v m">{pos?.[a] != null ? pos[a]!.toFixed(2) : dash}</span>
        {#if view === 'advanced'}<span class="hint m">{lim(a)}</span>{/if}
      </div>
    {/each}
  </div>

  {#if view === 'advanced'}
    <div class="row wrap homes">
      <AskButton {ask} key="all" text={homeAsk(app, [])} onyes={homeAnyway} askid="th-ask-home" class="btn" disabled={homeWhy !== null} aria-describedby={why.move ? ids.lock : undefined} title={homeWhy ?? 'Home every axis'} onclick={() => home([], 'all')} data-testid="home-all">Home all</AskButton>
      {#each AXES as a (a)}
        <AskButton {ask} key={a} text={homeAsk(app, [a])} onyes={homeAnyway} askid="th-ask-home" class="btn" disabled={axisHomeWhy(a) !== null} aria-describedby={why.move && homingWhy(config, a) === null ? ids.lock : undefined} title={axisHomeWhy(a) ?? `Home ${a.toUpperCase()}`} onclick={() => home([a], a)} data-testid={`home-${a}`}>{a.toUpperCase()}</AskButton>
      {/each}
      <span class="grow"></span>
      <button class="btn" disabled={why.move !== null || app.isBusy('machine.enable')} aria-describedby={why.move ? ids.lock : undefined} title={why.move ?? 'Enable the motors (holding torque)'} onclick={() => app.run('machine.enable', {})} data-testid="motors-on">Motors on</button>
      <button class="btn" disabled={why.move !== null || app.isBusy('machine.disable')} aria-describedby={why.move ? ids.lock : undefined} title={why.move ?? 'Release the motors (homing is lost)'} onclick={() => app.run('machine.disable', {})} data-testid="motors-off">Release</button>
    </div>
  {/if}

  <div class="jog" class:locked={why.move !== null}>
    <div class="pad">
      <button class="btn" style:grid-area="yp" disabled={jw('y') !== null} title={jw('y') ?? `Y +${step} mm`} onclick={() => jog('y', 1)} aria-describedby={described('y')} data-testid="jog-y+">Y+</button>
      <button class="btn" style:grid-area="xm" disabled={jw('x') !== null} title={jw('x') ?? `X −${step} mm`} onclick={() => jog('x', -1)} aria-describedby={described('x')} data-testid="jog-x-">X−</button>
      <AskButton {ask} key="pad" pad text={homeAsk(app, [])} onyes={homeAnyway} askid="th-ask-home" class="btn" style="grid-area: hm" disabled={homeWhy !== null} title={homeWhy ?? 'Home all axes'} aria-label="Home all" onclick={() => home([], 'pad')} aria-describedby={homeWhy && why.move ? ids.lock : undefined} data-testid="pad-home"><HouseIcon aria-hidden="true" /></AskButton>
      <button class="btn" style:grid-area="xp" disabled={jw('x') !== null} title={jw('x') ?? `X +${step} mm`} onclick={() => jog('x', 1)} aria-describedby={described('x')} data-testid="jog-x+">X+</button>
      <button class="btn" style:grid-area="ym" disabled={jw('y') !== null} title={jw('y') ?? `Y −${step} mm`} onclick={() => jog('y', -1)} aria-describedby={described('y')} data-testid="jog-y-">Y−</button>
    </div>
    <div class="zcol">
      <button class="btn" disabled={jw('z') !== null} title={jw('z') ?? `Z +${step} mm: nozzle away from the bed`} onclick={() => jog('z', 1)} aria-describedby={described('z')} data-testid="jog-z+">Z+</button>
      <span class="bed lbl" title="Z− brings the nozzle closer to the bed">bed ↓</span>
      <button class="btn" disabled={jw('z') !== null} title={jw('z') ?? `Z −${step} mm: nozzle toward the bed`} onclick={() => jog('z', -1)} aria-describedby={described('z')} data-testid="jog-z-">Z−</button>
    </div>
    <div class="side">
      <span class="lbl">Step, mm</span>
      <div class="steps" role="group" aria-label="Jog step, mm">
        {#each JOG_STEPS as s (s)}
          <button class="btn num" aria-pressed={step === s} title={why.move ?? `Jog ${s} mm a click`} onclick={() => (step = s)} disabled={why.move !== null} aria-describedby={why.move ? ids.lock : undefined}>{s}</button>
        {/each}
      </div>
      {#if view === 'advanced'}
        <label class="lbl" for={`${uid}-speed`}>Jog speed, mm/s</label>
        <input
          class="field"
          id={`${uid}-speed`}
          bind:value={speed}
          inputmode="decimal"
          placeholder="default"
          disabled={why.move !== null}
          aria-invalid={speedWhy !== null}
          aria-describedby={speedWhy ? ids.speed : why.move ? ids.lock : undefined}
          title={why.move ?? `${rangeText(SPEED)}; empty: the daemon's jog speed`}
          data-testid="jog-speed"
        />
        {#if speedWhy}<p class="fielderr" id={ids.speed} data-testid="jog-speed-err">{speedWhy}</p>{/if}
      {:else}
        <div class="er">
          <button class="btn" disabled={jw('e') !== null} aria-describedby={described('e')} title={jw('e') ?? `Extrude ${eMm} mm. ${hotText}`} onclick={() => extrude(1)} data-testid="extrude">Extrude {eMm ?? dash} mm</button>
          <button class="btn" disabled={jw('e') !== null} aria-describedby={described('e')} title={jw('e') ?? `Retract ${eMm} mm. ${hotText}`} onclick={() => extrude(-1)} data-testid="retract">Retract {eMm ?? dash} mm</button>
        </div>
        {#if eFieldWhy && !why.move}<p class="fielderr" id={ids.e} data-testid="e-err">{eFieldWhy} (the advanced view's field)</p>{/if}
      {/if}
    </div>
  </div>

  {#if view === 'advanced'}
    <div class="sect">
      <span class="lbl">Extruder</span>
      <div class="row ext">
        <input
          class="field"
          bind:value={eLen}
          inputmode="decimal"
          aria-label="Length, mm"
          title={why.move ?? `Length: ${rangeText(LEN)}`}
          placeholder="mm"
          list={`${uid}-esteps`}
          disabled={why.move !== null}
          aria-invalid={!lenR.ok}
          aria-describedby={eFieldWhy ? ids.e : undefined}
          data-testid="e-len"
        />
        <datalist id={`${uid}-esteps`}>{#each E_STEPS as s (s)}<option value={s}></option>{/each}</datalist>
        <input
          class="field"
          bind:value={eSpeed}
          inputmode="decimal"
          aria-label="Speed, mm/s"
          title={why.move ?? `Filament speed: ${rangeText(ESPEED)}; empty: the daemon's`}
          placeholder="mm/s"
          disabled={why.move !== null}
          aria-invalid={!eSpeedR.ok}
          aria-describedby={eFieldWhy ? ids.e : undefined}
          data-testid="e-speed"
        />
        <button class="btn" disabled={jw('e') !== null} aria-describedby={described('e')} title={jw('e') ?? `Extrude ${eMm} mm. ${hotText}`} onclick={() => extrude(1)} data-testid="extrude">Extrude {eMm ?? dash} mm</button>
        <button class="btn" disabled={jw('e') !== null} aria-describedby={described('e')} title={jw('e') ?? `Retract ${eMm} mm. ${hotText}`} onclick={() => extrude(-1)} data-testid="retract">Retract {eMm ?? dash} mm</button>
      </div>
      {#if eFieldWhy}<p class="fielderr" id={ids.e} data-testid="e-err">{eFieldWhy}</p>{/if}
    </div>
    <dl class="kv">
      <div>
        <dt>Endstops</dt>
        <dd class="row ends">
          <span data-testid="endstops">{endstops ? endstops.map((e) => `${e.axis} ${e.triggered ? 'triggered' : 'open'}`).join(' · ') || 'none' : 'not read'}</span>
          <button class="btn sm" disabled={why.move !== null || app.isBusy('machine.endstops')} title={why.move ?? 'Read every endstop now'} onclick={readEndstops} data-testid="endstops-read">Read</button>
        </dd>
      </div>
      <div title="The motors' position (machine coordinates)">
        <dt>Motors</dt>
        <dd>{machine?.motor_position ? `${fmt(machine.motor_position.x, 2)} · ${fmt(machine.motor_position.y, 2)} · ${fmt(machine.motor_position.z, 3)}` : dash}</dd>
      </div>
      <div title="The bed mesh's correction at the toolhead (motor Z − logical Z)">
        <dt>Mesh correction</dt>
        <dd>{mesh ? `${mesh.mesh >= 0 ? '+' : ''}${mesh.mesh.toFixed(3)} mm${mesh.fade < 1 ? ` (fade ${(mesh.fade * 100).toFixed(0)}%)` : ''}` : 'none'}</dd>
      </div>
    </dl>
  {/if}
</div>

<style>
  .thline {
    /* Never squeezed by a crowded panel (its overflow is hidden). */
    flex: none;
    margin: 0;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pos {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: 8px;
  }
  .tile {
    display: flex;
    flex-direction: column;
    gap: 2px;
    padding: 8px 10px;
    border-radius: var(--r);
    background: var(--surface-2);
    border: 1px solid var(--border);
    min-width: 0;
  }
  .tile .v {
    font-size: 20px;
    font-weight: 500;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .dot {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    border: 1.5px solid var(--text-3);
    flex: none;
  }
  .dot.on {
    background: var(--ok);
    border-color: var(--ok);
  }
  .hm {
    font-size: var(--f-xs);
    color: var(--text-3);
  }
  .hm.on {
    color: var(--ok);
  }
  .homes :global(.btn) {
    min-width: 40px;
  }
  .jog {
    display: grid;
    grid-template-columns: auto auto minmax(0, 1fr);
    gap: var(--s3);
    align-items: start;
  }
  .jog.locked .pad,
  .jog.locked .zcol {
    opacity: 0.75;
  }
  .pad {
    display: grid;
    grid-template-columns: repeat(3, 44px);
    grid-template-rows: repeat(3, 44px);
    grid-template-areas: '. yp .' 'xm hm xp' '. ym .';
    gap: 6px;
  }
  .pad .btn,
  .zcol .btn {
    padding: 0;
    height: 44px;
    width: 44px;
  }
  .zcol {
    display: grid;
    grid-template-rows: 44px 44px 44px;
    gap: 6px;
    justify-items: center;
    align-items: center;
  }
  .bed {
    text-transform: uppercase;
  }
  .side {
    display: flex;
    flex-direction: column;
    gap: 6px;
    min-width: 0;
  }
  .steps {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 4px;
  }
  .steps .btn {
    padding: 0 2px;
    height: 32px;
  }
  .er {
    display: grid;
    gap: 6px;
  }
  .ext .field {
    flex: 1 1 0;
    min-width: 50px;
  }
  .ends {
    gap: var(--s2);
    justify-content: flex-end;
  }
  /* Narrow: smaller pad buttons; narrower still, the step and extruder
     column goes under the pad. */
  @container panel (max-width: 400px) {
    .pad {
      grid-template-columns: repeat(3, 38px);
      grid-template-rows: repeat(3, 38px);
      gap: 5px;
    }
    .pad :global(.btn),
    .zcol .btn {
      height: 38px;
      width: 38px;
    }
    .zcol {
      grid-template-rows: 38px 38px 38px;
      gap: 5px;
    }
    .jog {
      gap: var(--s2);
    }
    .tile .v {
      font-size: 17px;
    }
    .tile {
      padding: 6px 8px;
    }
  }
  @container panel (max-width: 300px) {
    .jog {
      grid-template-columns: auto auto;
    }
    .side {
      grid-column: 1 / -1;
    }
    .er {
      grid-template-columns: 1fr 1fr;
    }
    .pad {
      grid-template-columns: repeat(3, 34px);
      grid-template-rows: repeat(3, 34px);
      gap: 4px;
    }
    .pad :global(.btn),
    .zcol .btn {
      height: 34px;
      width: 34px;
    }
    .zcol {
      grid-template-rows: 34px 34px 34px;
      gap: 4px;
    }
    .er .btn {
      padding: 0 4px;
    }
  }
  /* Fingers (stage 5): on a coarse pointer the pad, Z and the steps
     keep 44 px whatever the width; a narrow panel puts the step and
     extruder column under the pad instead. */
  @media (pointer: coarse) {
    .pad,
    .jog .pad {
      grid-template-columns: repeat(3, 44px);
      grid-template-rows: repeat(3, 44px);
    }
    .pad :global(.btn),
    .zcol .btn {
      height: 44px;
      width: 44px;
    }
    .zcol {
      grid-template-rows: 44px 44px 44px;
    }
    .steps .btn {
      height: 44px;
    }
    @container panel (max-width: 400px) {
      .jog {
        grid-template-columns: auto auto;
      }
      .side {
        grid-column: 1 / -1;
      }
    }
  }
</style>
