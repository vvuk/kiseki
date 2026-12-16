<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Live tune (docs/proposals/web-ui-proposal.md section 6): what is
  // changed while a print runs. Basic: the Z offset by 0.01, 0.05, 0.10
  // or 0.25 mm down (first row) or up (`gcode_offset.adjust`, one step in
  // flight at a time), the speed and flow factors (`factors.set`,
  // sent on release; the number shows the dragged value while held, then
  // the object's), the active toolhead's part fan (`fan.set`; a fan set by
  // its rule shows the rule). Advanced: the offset back to 0 and X/Y,
  // pressure advance and smooth time (`SET_PRESSURE_ADVANCE`; not an
  // object field: shows what this page last set, and the daemon's answer
  // on request), the speed limits (`SET_VELOCITY_LIMIT`, read back from
  // `motion`; back to the config's), the shapers in use. The console
  // lines are refused during a job (disabled, with the reason).
  import ReleaseSlider from '../../control/ReleaseSlider.svelte';
  import { FACTOR_MAX, FACTOR_MIN, FACTOR_STEP, fanPercent, reasons, stateWhy } from '../../control/controls';
  import { ACCEL_MAX_UNKNOWN, OFFSET_XY_MAX, PA_MAX, SCV_MAX_UNKNOWN, SMOOTH_MAX, VELOCITY_MAX_UNKNOWN, firstWhy, parseNum, rangeText, type NumSpec } from '../../control/numbers';
  import LockLine from './LockLine.svelte';
  import { Actions } from '../../control/actions';
  import { dash, fmt } from '../../monitor/format';
  import type { PanelProps } from '../types';
  import type { ConfigObj, DaemonObj, FactorsObj, FanObj, GcodeOffsetObj, JobObj, MotionObj, ShaperAxis, ShaperObj, Summary, ToolheadObj } from '../../api/types';
  import { limitLine, paLine, tuneMemory, type TuneContext } from './tune.svelte';

  let { app, objs, view }: PanelProps = $props();
  const uid = $props.id();
  const act = $derived(new Actions(app));

  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const why = $derived(reasons(stateWhy(app), summary));
  const job = $derived(objs.get<JobObj>('job'));
  // What a pressure advance set from this page holds for (tune.svelte.ts).
  const ctx = $derived<TuneContext>({ hello: app.hello, generation: objs.generation, job: job ? `${job.state}:${job.id}` : 'none' });
  $effect(() => tuneMemory.check(ctx));
  const offset = $derived(objs.get<GcodeOffsetObj>('gcode_offset'));
  const factors = $derived(objs.get<FactorsObj>('factors'));
  const motion = $derived(objs.get<MotionObj>('motion'));
  const kin = $derived(objs.get<ConfigObj>('config')?.kinematics ?? null);
  const shaper = $derived(objs.get<ShaperObj>('shaper'));
  const fanId = $derived(objs.get<ToolheadObj>('toolhead')?.part_fan ?? null);
  const fan = $derived(fanId ? objs.get<FanObj>(fanId) : null);
  const fanName = $derived(fanId?.replace(/^fans\./, '') ?? null);

  // The Z offset steps, mm (the TUI's Live tune has the same): closer to
  // the bed on the first row, away on the second, columns by size.
  const Z_OFFSET_STEPS = [0.01, 0.05, 0.1, 0.25] as const;
  const Z_OFFSET_ROWS = [...Z_OFFSET_STEPS.map((m) => -m), ...Z_OFFSET_STEPS];
  const z = (v: number | null | undefined) => (v == null ? dash : `${v >= 0 ? '+' : '−'}${Math.abs(v).toFixed(3)}`);
  const offsetWhy = $derived(why.offset ?? (app.isBusy('gcode_offset.adjust') ? 'Waiting for the last step' : null));

  // The dragged value while a slider is held.
  let held = $state<Record<string, number | undefined>>({});
  const hold = (k: string) => (v: number | undefined) => {
    if (held[k] !== v) held = { ...held, [k]: v };
  };

  // The number fields (control/numbers.ts): a field that does not parse
  // or is out of range disables its Set and says why below it.
  const OFFX: NumSpec = { label: 'X offset', unit: 'mm', min: -OFFSET_XY_MAX, max: OFFSET_XY_MAX, signed: true, empty: null };
  const OFFY: NumSpec = { ...OFFX, label: 'Y offset' };
  const PA: NumSpec = { label: 'Pressure advance', unit: 's', min: 0, max: PA_MAX, empty: null };
  const SMOOTH: NumSpec = { label: 'Smooth time', unit: 's', min: 0, max: SMOOTH_MAX, empty: null };
  const VEL = $derived<NumSpec>({ label: 'Speed', unit: 'mm/s', min: 0, minExclusive: true, max: kin?.max_velocity ?? VELOCITY_MAX_UNKNOWN, empty: null });
  const ACC = $derived<NumSpec>({ label: 'Accel', unit: 'mm/s²', min: 0, minExclusive: true, max: kin?.max_accel ?? ACCEL_MAX_UNKNOWN, empty: null });
  const SCV = $derived<NumSpec>({ label: 'Corner velocity', unit: 'mm/s', min: 0, max: kin?.square_corner_velocity ?? SCV_MAX_UNKNOWN, empty: null });
  const ids = $derived({ lock: `${uid}-lock`, line: `${uid}-line`, xy: `${uid}-xy-err`, pa: `${uid}-pa-err`, lim: `${uid}-lim-err` });

  // ---- Advanced: X/Y offset.
  let offX = $state('');
  let offY = $state('');
  const xR = $derived(parseNum(offX, OFFX));
  const yR = $derived(parseNum(offY, OFFY));
  const xyWhy = $derived(firstWhy(xR, yR));
  function setXY() {
    if (!xR.ok || !yR.ok) return;
    void act.setOffsetXY(xR.value, yR.value).then((r) => {
      if (r) offX = offY = '';
    });
  }

  // ---- Advanced: pressure advance.
  let pa = $state('');
  let smooth = $state('');
  const paR = $derived(parseNum(pa, PA));
  const smoothR = $derived(parseNum(smooth, SMOOTH));
  const paWhy = $derived(firstWhy(paR, smoothR));
  async function setPA() {
    if (!paR.ok || !smoothR.ok) return;
    const [a, s] = [paR.value, smoothR.value];
    const line = paLine(a, s);
    if (!line) return;
    const at = ctx;
    const r = await app.run('gcode.run', { line });
    if (r) {
      tuneMemory.check(at);
      const before = tuneMemory.pa;
      tuneMemory.pa = { advance: a ?? before?.advance ?? null, smooth: s ?? before?.smooth ?? null, at: Date.now(), ctx: at };
      pa = smooth = '';
    }
  }
  async function askPA() {
    const at = ctx;
    const r = await app.run('gcode.run', { line: 'SET_PRESSURE_ADVANCE' });
    if (r) tuneMemory.paReport = { lines: r.output, at: Date.now(), ctx: at };
  }
  const hm = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });

  // ---- Advanced: speed limits.
  let vel = $state('');
  let acc = $state('');
  let scv = $state('');
  const velR = $derived(parseNum(vel, VEL));
  const accR = $derived(parseNum(acc, ACC));
  const scvR = $derived(parseNum(scv, SCV));
  const limWhy = $derived(firstWhy(velR, accR, scvR));
  async function setLimits() {
    if (!velR.ok || !accR.ok || !scvR.ok) return;
    const line = limitLine({ velocity: velR.value, accel: accR.value, scv: scvR.value });
    if (!line) return;
    if (await app.run('gcode.run', { line })) vel = acc = scv = '';
  }
  const configLine = $derived(kin && kin.max_velocity != null && kin.max_accel != null && kin.square_corner_velocity != null ? limitLine({ velocity: kin.max_velocity, accel: kin.max_accel, scv: kin.square_corner_velocity }) : null);
  const atConfig = $derived(!!kin && !!motion && motion.velocity === kin.max_velocity && motion.accel === kin.max_accel && motion.square_corner_velocity === kin.square_corner_velocity);
  const busyLine = $derived(app.isBusy('gcode.run'));
  const shaperText = (a: ShaperAxis | undefined) => (!a || !a.type || a.type === 'none' ? 'none' : `${a.type.toUpperCase()} · ${fmt(a.frequency, 1, 'Hz')}`);
</script>

<div class="pp tune">
  <LockLine reason={why.factors ?? why.offset} id={ids.lock} testid="tune-lock" />
  <div class="zrow">
    <span class="lbl">Z offset</span>
    <span class="zval m" data-testid="z-offset">{z(offset?.z)}<small>mm</small></span>
  </div>
  <div class="steps">
    {#each Z_OFFSET_ROWS as mm (mm)}
      <button class="btn num" disabled={offsetWhy !== null} aria-describedby={why.offset ? ids.lock : undefined} title={offsetWhy ?? `Z offset ${mm > 0 ? '+' : '−'}${Math.abs(mm)} mm (${mm < 0 ? 'closer to the bed' : 'away from the bed'})`} onclick={() => act.adjustOffset('z', mm)} data-testid={`z-${mm}`}>
        {mm > 0 ? '+' : '−'}{Math.abs(mm).toFixed(2)}
      </button>
    {/each}
  </div>
  <p class="hint">Minus is closer to the bed. Applies from the next planned move, also while printing.</p>

  {#each [['speed', 'Speed'], ['flow', 'Flow']] as const as [key, label] (key)}
    {@const v = factors?.[key]}
    {@const outside = v !== undefined && (v < FACTOR_MIN || v > FACTOR_MAX)}
    <!-- The slider's range takes in the value in force (one set by a line
         outside FACTOR_MIN..FACTOR_MAX), so its thumb shows it and one
         key press moves one step from it, never jumps to the end; a value
         off the 5 % grid is stepped by 1 %. -->
    {@const lo = v !== undefined ? Math.min(FACTOR_MIN, v) : FACTOR_MIN}
    {@const hi = v !== undefined ? Math.max(FACTOR_MAX, v) : FACTOR_MAX}
    {@const st = v === undefined || (Number.isInteger(v) && (v - lo) % FACTOR_STEP === 0) ? FACTOR_STEP : 1}
    <div class="slide">
      <div class="row">
        <span class="lbl grow">{label}</span>
        <span class="m val" class:held={held[key] !== undefined} data-testid={`${key}-value`}>{held[key] !== undefined ? `${held[key]}%` : v !== undefined ? `${v}%` : dash}</span>
      </div>
      <ReleaseSlider
        value={v ?? 100}
        min={lo}
        max={hi}
        step={st}
        send={(x) => act.setFactors({ [key]: x })}
        label={`${key} factor, %`}
        valuetext={(t) => `${t} %`}
        testid={`${key}-slider`}
        disabled={why.factors !== null || !factors}
        describedby={why.factors ? ids.lock : undefined}
        onhold={hold(key)}
      />
      {#if outside}<p class="hint" data-testid={`${key}-outside`}>{v}% is outside the usual {FACTOR_MIN}..{FACTOR_MAX} % (set by a line): the slider runs {lo}..{hi} % while it is</p>{/if}
    </div>
  {/each}

  <div class="slide">
    <div class="row">
      <span class="lbl grow" title={fanName ? `The active toolhead's part fan: ${fanName}` : ''}>Part fan</span>
      {#if fan && !fan.rule}<span class="m val" class:held={held.fan !== undefined} data-testid="fan-value">{held.fan !== undefined ? `${held.fan}%` : `${fanPercent(fan.duty)}%`}</span>{/if}
    </div>
    {#if !fanId}
      <p class="hint">The active toolhead has no part fan.</p>
    {:else if !fan}
      <p class="hint">{dash}</p>
    {:else if fan.rule}
      <p class="hint" data-testid="fan-rule" title="Set by its config rule, not by hand">Set by its rule: <b>{fan.rule}</b> ({fanPercent(fan.duty)}% now)</p>
    {:else}
      <ReleaseSlider
        value={fanPercent(fan.duty)}
        min={0}
        max={100}
        step={5}
        send={(x) => act.setFan(fanName!, x / 100)}
        label={`part fan ${fanName} duty, %`}
        valuetext={(t) => `${t} %`}
        testid="fan-slider"
        disabled={why.heat !== null}
        describedby={why.heat ? ids.lock : undefined}
        onhold={hold('fan')}
      />
      {#if fan.forced}<p class="hint">Held on by {fan.heater ?? 'the device'} while hot (set: {fanPercent(fan.set_duty)}%).</p>{/if}
    {/if}
  </div>

  {#if view === 'advanced'}
    <div class="sect">
      <div class="row wrap">
        <span class="lbl grow">G-code offset</span>
        <span class="m hint">X {z(offset?.x)} · Y {z(offset?.y)}</span>
      </div>
      <div class="pair">
        <input class="field" bind:value={offX} inputmode="decimal" placeholder="X mm" aria-label="X offset, mm" disabled={why.offset !== null} aria-invalid={!xR.ok} aria-describedby={xyWhy ? ids.xy : undefined} title={why.offset ?? `X offset: ${rangeText(OFFX)}`} data-testid="off-x" />
        <input class="field" bind:value={offY} inputmode="decimal" placeholder="Y mm" aria-label="Y offset, mm" disabled={why.offset !== null} aria-invalid={!yR.ok} aria-describedby={xyWhy ? ids.xy : undefined} title={why.offset ?? `Y offset: ${rangeText(OFFY)}`} data-testid="off-y" />
        <button
          class="btn"
          disabled={why.offset !== null || xyWhy !== null || (!offX.trim() && !offY.trim()) || app.isBusy('gcode_offset.set')}
          aria-describedby={why.offset ? ids.lock : xyWhy ? ids.xy : undefined}
          title={why.offset ?? xyWhy ?? 'Set the X and Y offsets typed'}
          onclick={setXY}
          data-testid="xy-set">Set XY</button
        >
        <button class="btn" disabled={why.offset !== null || app.isBusy('gcode_offset.set') || offset?.z === 0} title={why.offset ?? (offset?.z === 0 ? 'The Z offset is 0' : 'The Z offset back to 0')} onclick={() => app.run('gcode_offset.set', { z: 0 })} data-testid="z-reset">Z to 0</button>
      </div>
      {#if xyWhy}<p class="fielderr" id={ids.xy} data-testid="xy-err">{xyWhy}</p>{/if}
    </div>

    <div class="sect">
      <LockLine reason={!why.factors ? why.tuneLine : null} id={ids.line} testid="line-lock" prefix="Console lines" />
      <div class="pair">
        <label><span class="lbl">Pressure adv., s</span><input class="field" bind:value={pa} inputmode="decimal" placeholder="–" disabled={why.tuneLine !== null} aria-invalid={!paR.ok} aria-describedby={paWhy ? ids.pa : undefined} title={why.tuneLine ?? `SET_PRESSURE_ADVANCE ADVANCE= (${rangeText(PA)})`} data-testid="pa" /></label>
        <label><span class="lbl">Smooth time, s</span><input class="field" bind:value={smooth} inputmode="decimal" placeholder="–" disabled={why.tuneLine !== null} aria-invalid={!smoothR.ok} aria-describedby={paWhy ? ids.pa : undefined} title={why.tuneLine ?? `SET_PRESSURE_ADVANCE SMOOTH_TIME= (${rangeText(SMOOTH)})`} data-testid="smooth" /></label>
        <button
          class="btn"
          disabled={why.tuneLine !== null || paWhy !== null || busyLine || (!pa.trim() && !smooth.trim())}
          aria-describedby={why.tuneLine ? (why.factors ? ids.lock : ids.line) : paWhy ? ids.pa : undefined}
          title={why.tuneLine ?? paWhy ?? 'Send SET_PRESSURE_ADVANCE'}
          onclick={setPA}
          data-testid="pa-set">Set</button
        >
      </div>
      {#if paWhy}<p class="fielderr" id={ids.pa} data-testid="pa-err">{paWhy}</p>{/if}
      <div class="row">
        <p class="hint grow" data-testid="pa-last">
          {#if tuneMemory.pa}Set from this page at {hm(tuneMemory.pa.at)}: {tuneMemory.pa.advance ?? dash} s, smooth {tuneMemory.pa.smooth ?? dash} s (a macro or another client may have changed it since; Ask shows the value in force).{:else}The value in force is not served: Ask shows it.{/if}
        </p>
        <button class="btn sm ghost" disabled={why.tuneLine !== null || busyLine} title={why.tuneLine ?? 'Ask the daemon (a bare SET_PRESSURE_ADVANCE)'} onclick={askPA} data-testid="pa-ask">Ask</button>
      </div>
      {#if tuneMemory.paReport}<p class="hint m report" data-testid="pa-report">{hm(tuneMemory.paReport.at)}: {tuneMemory.paReport.lines.join(' · ') || 'no output'}</p>{/if}
    </div>

    <div class="sect">
      <div class="pair">
        <label><span class="lbl">Speed, mm/s</span><input class="field" bind:value={vel} inputmode="decimal" placeholder={fmt(motion?.velocity, 0)} disabled={why.tuneLine !== null} aria-invalid={!velR.ok} aria-describedby={limWhy ? ids.lim : undefined} title={why.tuneLine ?? `Max speed in force ${fmt(motion?.velocity, 0, 'mm/s')}; ${rangeText(VEL)} (the config's)`} data-testid="vel" /></label>
        <label><span class="lbl">Accel, mm/s²</span><input class="field" bind:value={acc} inputmode="decimal" placeholder={fmt(motion?.accel, 0)} disabled={why.tuneLine !== null} aria-invalid={!accR.ok} aria-describedby={limWhy ? ids.lim : undefined} title={why.tuneLine ?? `Max accel in force ${fmt(motion?.accel, 0, 'mm/s²')}; ${rangeText(ACC)} (the config's)`} data-testid="acc" /></label>
        <label><span class="lbl">Corner, mm/s</span><input class="field" bind:value={scv} inputmode="decimal" placeholder={fmt(motion?.square_corner_velocity, 1)} disabled={why.tuneLine !== null} aria-invalid={!scvR.ok} aria-describedby={limWhy ? ids.lim : undefined} title={why.tuneLine ?? `Square corner velocity in force ${fmt(motion?.square_corner_velocity, 1, 'mm/s')}; ${rangeText(SCV)}`} data-testid="scv" /></label>
        <button
          class="btn"
          disabled={why.tuneLine !== null || limWhy !== null || busyLine || (!vel.trim() && !acc.trim() && !scv.trim())}
          aria-describedby={why.tuneLine ? (why.factors ? ids.lock : ids.line) : limWhy ? ids.lim : undefined}
          title={why.tuneLine ?? limWhy ?? 'Send SET_VELOCITY_LIMIT'}
          onclick={setLimits}
          data-testid="limits-set">Set</button
        >
      </div>
      {#if limWhy}<p class="fielderr" id={ids.lim} data-testid="lim-err">{limWhy}</p>{/if}
      <div class="row">
        <p class="hint grow">{atConfig ? "Limits in force: the config's." : `In force: ${fmt(motion?.velocity, 0)} · ${fmt(motion?.accel, 0)} · ${fmt(motion?.square_corner_velocity, 1)}; config ${fmt(kin?.max_velocity, 0)} · ${fmt(kin?.max_accel, 0)} · ${fmt(kin?.square_corner_velocity, 1)}.`}</p>
        <button
          class="btn sm ghost"
          disabled={why.tuneLine !== null || busyLine || !configLine || atConfig}
          title={why.tuneLine ?? (atConfig ? 'Already the config’s values' : (configLine ?? "The config's values are not known"))}
          onclick={() => configLine && app.run('gcode.run', { line: configLine })}
          data-testid="limits-config">Config's values</button
        >
      </div>
    </div>

    <dl class="kv">
      <div><dt>Shaper X</dt><dd>{shaperText(shaper?.x)}</dd></div>
      <div><dt>Shaper Y</dt><dd>{shaperText(shaper?.y)}</dd></div>
    </dl>
  {/if}
</div>

<style>
  .zrow {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s2);
  }
  .zval {
    font-size: 22px;
    font-weight: 600;
  }
  .zval small {
    margin-left: 4px;
    font-size: 14px;
    color: var(--text-2);
    font-weight: 500;
  }
  .steps {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: 6px;
  }
  .steps .btn {
    padding: 0 4px;
  }
  .slide {
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  .val {
    font-size: 14px;
    font-weight: 500;
  }
  .val.held {
    color: var(--accent-text);
  }
  .pair {
    display: flex;
    gap: 6px;
    align-items: flex-end;
  }
  .pair > .field {
    flex: 1 1 0;
  }
  .pair label {
    display: flex;
    flex-direction: column;
    gap: 4px;
    flex: 1 1 0;
    min-width: 0;
  }
  .pair .lbl {
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .report {
    word-break: break-word;
  }
  .pair > .btn {
    flex: none;
  }
  @container panel (max-width: 340px) {
    .pair {
      flex-wrap: wrap;
    }
    .pair label {
      flex: 1 1 40%;
    }
  }
</style>
