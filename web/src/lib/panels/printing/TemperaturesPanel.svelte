<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Temperatures. Basic: a
  // row per heater (its colour, now, power, a target field that sends on
  // Enter or its Set button, Off), the sensors read-only, the preheat
  // presets and All heaters off (idle only, the reason in its title).
  // Advanced: the chart (loaded on demand) with its span and a legend
  // whose rows hide and show their series, every fan (`FanRow`: a slider,
  // or its rule), each heater's control kind and limit, and the presets' editor. Options: `span` and `hidden`.
  import { untrack } from 'svelte';
  import { allOffBlocked, reasons, stateWhy } from '../../control/controls';
  import { parseNum, targetSpec, TARGET_MAX_UNKNOWN } from '../../control/numbers';
  import FanRow from './FanRow.svelte';
  import LockLine from './LockLine.svelte';
  import AskButton from '../../control/AskButton.svelte';
  import { Ask } from '../../control/ask.svelte';
  import { prefs } from '../../shell/prefs.svelte';
  import { Actions } from '../../control/actions';
  import { dash } from '../../monitor/format';
  import { heaterColor, heaterKinds, toolheadHeaters } from '../../shell/status';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, EddyCalibrationObj, FanObj, HeaterObj, JobObj, SensorObj, Summary } from '../../api/types';
  import { heatHistory, trackKey, trackLabel, type Track } from './heat-history.svelte';
  import { presets as presetStore, PRESET_NAME_MAX, PRESETS_MAX, presetsWhy, type Preset } from './presets.svelte';

  let { app, objs, view, options, setOptions, size }: PanelProps = $props();
  const act = $derived(new Actions(app));
  const store = presetStore();
  const uid = $props.id();

  const daemon = $derived(objs.get<DaemonObj>('daemon'));
  const summary = $derived<Summary | null>(daemon?.summary ?? null);
  const open = $derived(app.link === 'open' && !app.problem);
  const blocked = $derived(stateWhy(app));
  const why = $derived(reasons(blocked, summary));
  const allOffWhy = $derived(blocked ?? allOffBlocked(summary, daemon?.queue_running, objs.get<EddyCalibrationObj>('calibration.eddy')?.session != null));
  const lockId = $derived(`${uid}-lock`);
  const allOffId = $derived(`${uid}-alloff`);
  const heaters = $derived(objs.members<HeaterObj>('heaters'));
  const sensors = $derived(objs.members<SensorObj>('sensors'));
  const fans = $derived(objs.members<FanObj>('fans'));
  const names = $derived(heaters.map((h) => h.name));
  // The toolheads' heaters: the extruder colour and the presets' hotend
  // targets (by relation, never by name).
  const hotends = $derived(toolheadHeaters(objs));
  const kinds = $derived(heaterKinds(objs));
  const list = $derived(store.list(names, hotends, kinds));

  // All off asks first unless the settings say not to (the shared
  // confirmation: the first press only arms it); withdrawn when it can no
  // longer be sent. Its target is every heater.
  const ask = new Ask<string[]>((_, t) => allOffWhy === null && t.join('\n') === names.join('\n'));
  function allOff() {
    if (allOffWhy !== null) return;
    if (prefs.confirm('allOff')) {
      ask.arm('alloff', names);
      return;
    }
    void act.allHeatersOff();
  }
  function confirmAllOff() {
    if (allOffWhy !== null || !ask.take('alloff')) return;
    void act.allHeatersOff();
  }

  const t1 = (v: number | null | undefined) => (v == null || !Number.isFinite(v) ? dash : v.toFixed(1));

  // The target fields: what the user typed, per heater (absent: the
  // field shows the target in force).
  let typed = $state<Record<string, string>>({});
  const shownTarget = (name: string, h: HeaterObj) => typed[name] ?? (h.target != null && h.target > 0 ? String(Math.round(h.target)) : '');
  function edit(name: string, v: string) {
    typed = { ...typed, [name]: v };
  }
  function revert(name: string) {
    typed = Object.fromEntries(Object.entries(typed).filter(([k]) => k !== name));
  }
  // A typed target: plain decimal, 0 (or empty: off) to the heater's
  // limit (500 °C on this page when the daemon serves none).
  const parsed = (name: string, h: HeaterObj) => parseNum(typed[name] ?? '', targetSpec(name, h.max_target));
  const fieldWhy = (name: string, h: HeaterObj) => {
    if (typed[name] === undefined) return null;
    const r = parsed(name, h);
    return r.ok ? null : r.why;
  };
  const errId = (i: number) => `${uid}-t${i}`;
  function submit(name: string, h: HeaterObj) {
    if (typed[name] === undefined || why.heat) return;
    const r = parsed(name, h);
    // Refused: the field is marked and the reason shown under the table.
    if (!r.ok) return;
    revert(name);
    void act.setTarget(name, r.value ?? 0);
  }

  const limitOf = (name: string) => {
    const h = heaters.find((x) => x.name === name)?.value;
    return h ? (h.max_target ?? TARGET_MAX_UNKNOWN) : null;
  };
  /** Why preset `p` cannot be applied as a whole (null: it can): a
   *  target above its heater's limit. */
  function presetRefusal(p: Preset): string | null {
    for (const [name, t] of Object.entries(p.targets)) {
      const max = limitOf(name);
      if (max != null && t > max) return `Preset ${p.name}: ${name} ${t} °C is above its limit of ${max} °C; nothing was set (edit the preset)`;
    }
    return null;
  }
  /** Apply a preset: one `heater.set_target` per heater it names that
   *  this printer has (each sent once, never re-sent). A heater the
   *  printer lacks is skipped; a target above a heater's limit refuses
   *  the whole preset with a message, and nothing is sent. */
  function apply(p: Preset) {
    if (why.heat) return;
    const refusal = presetRefusal(p);
    if (refusal) {
      app.refuse('heater.set_target', refusal);
      return;
    }
    for (const [name, t] of Object.entries(p.targets)) if (names.includes(name)) void act.setTarget(name, t);
  }
  const usable = (p: Preset) => Object.keys(p.targets).some((n) => names.includes(n));
  const active = (p: Preset) =>
    usable(p) &&
    Object.entries(p.targets).every(([n, t]) => {
      const h = heaters.find((x) => x.name === n)?.value;
      return !h || Math.round(h.target ?? 0) === Math.round(t);
    });
  const presetTitle = (p: Preset) =>
    why.heat ??
    presetRefusal(p) ??
    (usable(p)
      ? Object.entries(p.targets)
          .filter(([n]) => names.includes(n))
          .map(([n, t]) => `${n} ${t > 0 ? `${t} °C` : 'off'}`)
          .join(', ')
      : 'Names no heater of this printer (edit the presets)');

  // ---- Advanced: the chart, its span and legend.
  type Span = '2m' | '10m' | '1h' | 'job';
  const SPANS: [Span, string][] = [
    ['2m', '2 min'],
    ['10m', '10 min'],
    ['1h', '1 h'],
    ['job', 'Job'],
  ];
  const span = $derived<Span>(SPANS.some(([s]) => s === options.span) ? (options.span as Span) : '10m');
  const hidden = $derived<string[]>(Array.isArray(options.hidden) ? (options.hidden as unknown[]).filter((x): x is string => typeof x === 'string') : []);
  const job = $derived(objs.get<JobObj>('job'));
  const spanS = $derived(span === '2m' ? 120 : span === '10m' ? 600 : span === '1h' ? 3600 : job && job.state !== 'none' && job.elapsed_s != null ? Math.max(60, job.elapsed_s + (job.paused_s ?? 0) + 10) : 600);
  const jobSpanWhy = $derived(job && job.state !== 'none' ? null : 'No job: shows 10 minutes');
  function setSpan(s: Span) {
    setOptions({ ...options, span: s });
  }
  function toggle(name: string) {
    setOptions({ ...options, hidden: hidden.includes(name) ? hidden.filter((n) => n !== name) : [...hidden, name] });
  }
  // Every series of the record (heaters seen before a reconnect too).
  const legend = $derived.by(() => {
    void heatHistory.tracks;
    const seen: { kind: Track['kind']; name: string; id: string; color: string }[] = [];
    const add = (kind: Track['kind'], name: string) => {
      if (seen.some((s) => s.kind === kind && s.name === name)) return;
      // `id`: the name in `hidden`; a fan may share a heater's name.
      const fan = kind === 'fan';
      seen.push({ kind, name, id: fan ? `fan:${name}` : name, color: fan ? `var(--ser-${(seen.length + 2) % 8})` : heaterColor(name, seen.length, hotends, kinds) });
    };
    for (const h of heaters) add('heater', h.name);
    for (const s of sensors) add('sensor', s.name);
    for (const t of heatHistory.tracks) if (t.kind !== 'fan') add(t.kind, t.name);
    for (const f of fans) add('fan', f.name);
    for (const t of heatHistory.tracks) if (t.kind === 'fan') add(t.kind, t.name);
    return seen;
  });
  const chartTracks = $derived(
    legend.flatMap((l) =>
      (l.kind === 'heater' ? (['temp', 'target'] as const) : l.kind === 'fan' ? (['duty'] as const) : (['temp'] as const)).map((field) => ({ track: { kind: l.kind, name: l.name, field }, id: l.id, color: l.color })),
    ),
  );
  const hiddenKeys = $derived(chartTracks.filter((c) => hidden.includes(c.id)).map((c) => trackKey(c.track)));
  // The chart needs room: at least 6 rows of the grid (one row of 88 px
  // by default) in the advanced view, where a lower panel says so; the
  // basic view's small chart (no axes) takes the height the table and the
  // presets leave (at most 260 px), and is left out under 70 px; the
  // advanced chart likewise, between 130 and 320 px.
  // (Or its body at least 540 px high: a tab with taller rows, stage 4.)
  const chartFits = $derived(size.h >= 6 || size.h === 0 || size.px.h >= 540);
  const rows = $derived(heaters.length + sensors.length);
  // The fans' section: its heading, a row each, and the "Held on" line of
  // one linked to a heater (always, so the chart keeps its height).
  const fansH = $derived(fans.length ? 45 + fans.reduce((h, f) => h + (f.value.heater ? 82 : 56), 0) : 0);
  const chartH = $derived(size.px.h ? Math.max(130, Math.min(320, Math.floor(size.px.h - 32 - 30 - 40 * rows - 80 - 34 * heaters.length - fansH - 44 - 40))) : 130);
  const miniRoom = $derived(size.px.h ? Math.min(260, Math.floor(size.px.h - 32 - 30 - 40 * rows - 44 - 20)) : 100);
  // No small chart in the top bar's popover (`popover` option).
  const miniFits = $derived(miniRoom >= 70 && options.popover !== true);

  // Opened from a heater chip (`options.focus`): that heater's target
  // field takes the focus once, when its row is there (the rows may come
  // a round trip after the popover opens).
  let root = $state<HTMLElement | null>(null);
  let focused = false;
  $effect(() => {
    const want = typeof options.focus === 'string' ? options.focus : null;
    if (!want || focused || !root || !names.includes(want)) return;
    const f = root.querySelector<HTMLInputElement>(`[data-testid="heater-${CSS.escape(want)}-target"]`);
    if (f) {
      focused = true;
      f.focus();
    }
  });
  const miniH = $derived(miniRoom);
  $effect(() => {
    if ((view === 'advanced' && chartFits) || (view === 'basic' && miniFits)) untrack(() => heatHistory.backfill());
  });
  const clockAt = (s: number | null) => (s == null ? dash : new Date(s * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }));
  const sourceLine = $derived.by(() => {
    const t = heatHistory.telemetry;
    if (t.state === 'loading') return "Reading the monitor's history…";
    if (t.state === 'off') return `Telemetry off: drawn from when this page opened (${clockAt(heatHistory.since)}). ${t.why}`;
    if (t.state === 'done' && t.from != null && heatHistory.since != null && t.from < heatHistory.since - 1) return `From the monitor's history since ${clockAt(t.from)}`;
    return `Drawn from when this page opened (${clockAt(heatHistory.since)})`;
  });

  // ---- Advanced: the presets' editor.
  // The editor keeps the typed text; it is read when saved: a name
  // given and used once, each target a plain number from 0 to its
  // heater's limit. A refusal names the preset and the heater.
  type Draft = { name: string; raw: Record<string, string> };
  let editing = $state<Draft[] | null>(null);
  let editNote = $state<string | null>(null);
  function startEdit() {
    editing = list.map((p) => ({ name: p.name, raw: Object.fromEntries(Object.entries(p.targets).map(([k, v]) => [k, String(v)])) }));
    editNote = null;
  }
  function editTarget(i: number, heater: string, v: string) {
    if (!editing) return;
    editing[i] = { ...editing[i], raw: { ...editing[i].raw, [heater]: v } };
  }
  function saveEdit() {
    if (!editing) return;
    const out: Preset[] = [];
    for (const [i, d] of editing.entries()) {
      const targets: Record<string, number> = {};
      for (const [h, raw] of Object.entries(d.raw)) {
        const r = parseNum(raw, { ...targetSpec(`${d.name.trim() || `Preset ${i + 1}`}: ${h}`, limitOf(h)), empty: null });
        if (!r.ok) {
          editNote = r.why;
          return;
        }
        if (r.value != null) targets[h] = r.value;
      }
      out.push({ name: d.name, targets });
    }
    editNote = presetsWhy(out, limitOf) ?? store.save(out, limitOf);
    if (!editNote) editing = null;
  }
</script>

<Aside>
  {#if heaters.length}
    {@const hot = heaters.filter((h) => (h.value.target ?? 0) > 0).length}
    <span>{hot ? `${hot} heating` : 'all off'}</span>
  {/if}
</Aside>

<div class="pp temps" class:adv={view === 'advanced'} bind:this={root}>
  <LockLine reason={why.heat} id={lockId} testid="temps-lock" />
  {#if !heaters.length && !sensors.length}
    <p class="hint">{open ? 'No heaters or sensors (yet).' : 'Not connected.'}</p>
  {/if}
  {#if heaters.length || sensors.length}
    <div class="table" role="table" aria-label="Heaters and sensors">
      <div class="tr th" role="row">
        <span class="lbl" role="columnheader">Heater</span>
        <span class="lbl r" role="columnheader">Now</span>
        <span class="lbl power" role="columnheader">Power</span>
        <span class="lbl" role="columnheader">Target</span>
        <span role="columnheader"><span class="sr-only">Off</span></span>
      </div>
      {#each heaters as { name, value: h }, i (name)}
        {@const dirty = typed[name] !== undefined}
        <div class="tr" role="row" data-testid={`heater-${name}`}>
          <span class="nm" role="cell"><i class="sw" style:background={heaterColor(name, i, hotends, kinds)}></i><span class="ell" title={name}>{name}</span></span>
          <span class="now m r" role="cell" data-testid={`heater-${name}-now`}>{t1(h.temp)}°</span>
          <span class="power" role="cell" title={`Heater power ${Math.round((h.duty ?? 0) * 100)} %`}>
            <span class="pbar"><span style:width={`${Math.round(Math.min(1, Math.max(0, h.duty ?? 0)) * 100)}%`} style:background={heaterColor(name, i, hotends, kinds)}></span></span>
            <span class="m pv">{Math.round((h.duty ?? 0) * 100)}%</span>
          </span>
          <span role="cell">
            <input
              class="field"
              class:dirty
              type="text"
              inputmode="numeric"
              value={shownTarget(name, h)}
              placeholder="off"
              aria-label={`${name} target, °C`}
              title={why.heat ?? `Type a target and press Enter (0 to ${h.max_target ?? `${TARGET_MAX_UNKNOWN} (limit not served)`} °C; empty or 0: off); Esc puts it back`}
              disabled={why.heat !== null}
              aria-invalid={fieldWhy(name, h) !== null}
              aria-describedby={why.heat ? lockId : fieldWhy(name, h) ? errId(i) : undefined}
              oninput={(e) => edit(name, (e.currentTarget as HTMLInputElement).value)}
              onkeydown={(e) => {
                if (e.key === 'Enter') submit(name, h);
                else if (e.key === 'Escape') revert(name);
              }}
              data-testid={`heater-${name}-target`}
            />
          </span>
          <span role="cell">
            {#if dirty}
              <button
                class="btn sm"
                disabled={why.heat !== null || fieldWhy(name, h) !== null}
                aria-describedby={why.heat ? lockId : fieldWhy(name, h) ? errId(i) : undefined}
                title={why.heat ?? fieldWhy(name, h) ?? `Set ${name} to ${typed[name] || 'off'}`}
                onclick={() => submit(name, h)}
                data-testid={`heater-${name}-set`}>Set</button
              >
            {:else}
              <button
                class="btn sm"
                disabled={why.heat !== null}
                aria-label={`${name} off`}
                aria-describedby={why.heat ? lockId : undefined}
                title={why.heat ?? `${name} off (target 0)`}
                onclick={() => act.setTarget(name, 0)}
                data-testid={`heater-${name}-off`}>Off</button
              >
            {/if}
          </span>
        </div>
      {/each}
      {#each sensors as { name, value: s }, i (name)}
        <div class="tr sensor" role="row" data-testid={`sensor-${name}`}>
          <span class="nm" role="cell"><i class="sw" style:background={heaterColor(name, heaters.length + i, hotends, kinds)}></i><span class="ell" title={name}>{name}</span></span>
          <span class="now m r" role="cell">{t1(s.temp)}°</span>
          <span class="kind" role="cell" class:fault={s.fault != null} title={s.fault ?? 'A temperature sensor without a heater'}>{s.fault ?? 'sensor'}</span>
        </div>
      {/each}
    </div>
    {#each heaters as { name, value: h }, i (name)}
      {#if fieldWhy(name, h)}<p class="fielderr" id={errId(i)} data-testid={`heater-${name}-err`}>{fieldWhy(name, h)}</p>{/if}
    {/each}
  {/if}

  {#if view === 'basic' && miniFits && (heaters.length || sensors.length)}
    <div class="mini" data-testid="mini-chart">
      {#await import('./TempChart.svelte')}
        <div class="chartwait" style:height={`${miniH}px`}></div>
      {:then m}
        <m.default history={heatHistory} tracks={chartTracks} span={spanS} hidden={hiddenKeys} height={miniH} compact />
      {:catch}
        <span></span>
      {/await}
    </div>
  {/if}

  {#if view === 'advanced'}
    <div class="sect chartsect">
      {#if chartFits}
        {#await import('./TempChart.svelte')}
          <div class="chartwait" style:height={`${chartH}px`}></div>
        {:then m}
          <m.default history={heatHistory} tracks={chartTracks} span={spanS} hidden={hiddenKeys} height={chartH} />
        {:catch e}
          <p class="hint">The chart did not load: {e instanceof Error ? e.message : String(e)}</p>
        {/await}
      {:else}
        <p class="hint">Make the panel at least 6 rows of 88 px high (about 540 px) for the chart.</p>
      {/if}
      <div class="row wrap legend" role="group" aria-label="Series shown">
        {#each legend as l (l.kind + l.name)}
          {@const label = trackLabel(l)}
          <button class="lg" aria-pressed={!hidden.includes(l.id)} title={hidden.includes(l.id) ? `Show ${label}` : `Hide ${label}`} onclick={() => toggle(l.id)} data-testid={`legend-${l.id}`}>
            <i style:background={l.color}></i>{label}
          </button>
        {/each}
        <span class="grow"></span>
        <div class="seg" role="radiogroup" aria-label="Span">
          {#each SPANS as [s, label] (s)}
            <button role="radio" aria-checked={span === s} title={s === 'job' ? (jobSpanWhy ?? 'Since the job started') : `The last ${label}`} onclick={() => setSpan(s)}>{label}</button>
          {/each}
        </div>
      </div>
      <p class="hint" data-testid="chart-source">{sourceLine}</p>
    </div>
    {#if fans.length}
      <div class="sect" data-testid="temps-fans">
        <span class="lbl">Fans</span>
        {#each fans as { name, value: f } (name)}<FanRow {app} {name} fan={f} why={why.heat} {lockId} />{/each}
      </div>
    {/if}
    {#if heaters.length}
      <dl class="kv">
        {#each heaters as { name, value: h } (name)}
          <div><dt>{name}</dt><dd>{h.control ?? dash} · limit {h.max_target != null ? `${Math.round(h.max_target)}°` : dash}</dd></div>
        {/each}
      </dl>
    {/if}
  {/if}

  <div class="row wrap presets push">
    {#if view === 'basic' && miniFits}<span class="hint span" title="The chart's span (the advanced view changes it)">{SPANS.find(([s]) => s === span)?.[1] ?? ''}</span>{/if}
    <span class="lbl">Preheat</span>
    <!-- Keyed by place: names are checked unique, but a key must never
         be able to collide (a duplicate key throws on every mount). -->
    {#each list as p, i (i)}
      <button class="btn sm" aria-pressed={active(p)} disabled={why.heat !== null || !usable(p)} aria-describedby={why.heat ? lockId : undefined} title={presetTitle(p)} onclick={() => apply(p)} data-testid={`preset-${p.name}`}>{p.name}</button>
    {/each}
    <span class="grow"></span>
    {#if view === 'advanced' && !editing}
      <button class="btn sm ghost" onclick={startEdit} data-testid="presets-edit">Edit presets…</button>
    {/if}
    <AskButton
      {ask}
      key="alloff"
      text={`Turn every heater off (target 0: ${names.join(', ') || 'none'})?`}
      onyes={confirmAllOff}
      askid="alloff-ask"
      class="btn sm alloff"
      title={allOffWhy ?? "Every heater's target 0 (only while the printer is idle; the emergency stop is the safety stop)"}
      disabled={allOffWhy !== null || app.isBusy('heater.off_all')}
      aria-describedby={allOffWhy ? (why.heat ? lockId : allOffId) : undefined}
      onclick={allOff}
      data-testid="all-off">All off</AskButton
    >
  </div>

  <!-- Never a visible line: it comes and goes with every short command and
       would move the panel. The button's tooltip shows the reason. -->
  {#if allOffWhy && !why.heat}<span class="sr-only" id={allOffId} data-testid="alloff-why">{allOffWhy}</span>{/if}
  {#if store.notice}<p class="hint warn" data-testid="presets-notice">{store.notice}</p>{/if}

  {#if view === 'advanced' && editing}
    <div class="sect editor" data-testid="presets-editor">
      <span class="lbl">Presets · stored in this browser · empty leaves a heater as it is, 0 turns it off</span>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
      <div class="scroll-cue" role="region" tabindex="0" aria-label="Presets">
        <table>
          <thead>
            <tr>
              <th>Name</th>
              {#each names as n (n)}<th>{n}</th>{/each}
              <th></th>
            </tr>
          </thead>
          <tbody>
            {#each editing as p, i (i)}
              <tr>
                <td><input class="field" value={p.name} maxlength={PRESET_NAME_MAX} aria-label={`Preset ${i + 1} name`} oninput={(e) => editing && (editing[i] = { ...editing[i], name: (e.currentTarget as HTMLInputElement).value })} /></td>
                {#each names as n (n)}
                  <td><input class="field" type="text" inputmode="numeric" value={p.raw[n] ?? ''} placeholder="–" aria-label={`Preset ${p.name} ${n} °C`} oninput={(e) => editTarget(i, n, (e.currentTarget as HTMLInputElement).value)} /></td>
                {/each}
                <td><button class="btn sm ghost" title="Remove this preset" onclick={() => editing && (editing = editing.filter((_, k) => k !== i))}>Remove</button></td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if editNote}<p class="hint warn" role="alert" data-testid="presets-note">{editNote}</p>{/if}
      <div class="row wrap">
        <button class="btn sm" disabled={editing.length >= PRESETS_MAX} onclick={() => editing && (editing = [...editing, { name: `Preset ${editing.length + 1}`, raw: {} }])}>Add</button>
        <button class="btn sm ghost" onclick={() => (store.reset(), (editing = null))} title="Forget this browser's presets">Shipped presets</button>
        <span class="grow"></span>
        <button class="btn sm ghost" onclick={() => (editing = null)}>Cancel</button>
        <button class="btn sm primary" onclick={saveEdit} data-testid="presets-save">Save</button>
      </div>
    </div>
  {/if}
</div>

<style>
  /* Room for Confirm and its X, so the row does not wrap when armed. */
  .presets :global(.alloff:not(.confirm, .no)) {
    min-width: 7rem;
  }
  .presets :global(.askbtn.armed:not(.pad) > button.alloff.confirm) {
    padding-inline: 6px;
  }
  .presets :global(.askbtn.armed:not(.pad) > button.alloff.no) {
    width: 32px;
  }
  .table {
    display: grid;
    grid-template-columns: minmax(64px, 1fr) auto minmax(90px, 140px) 74px auto;
    column-gap: var(--s3);
    row-gap: 6px;
    align-items: center;
  }
  .tr {
    display: contents;
  }
  .th > * {
    padding-bottom: 2px;
  }
  .r {
    text-align: right;
  }
  .nm {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
    font-size: 14px;
  }
  .ell {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .sw {
    width: 9px;
    height: 9px;
    border-radius: 2px;
    flex: none;
  }
  .now {
    font-size: 17px;
    min-width: 6ch; /* 100.0° as wide as 99.9° */
    white-space: nowrap;
  }
  .power {
    display: flex;
    align-items: center;
    gap: 8px;
    min-width: 0;
  }
  .pbar {
    flex: 1 1 auto;
    height: 5px;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
    min-width: 30px;
  }
  .pbar span {
    display: block;
    height: 100%;
    border-radius: 999px;
    transition: width 0.4s;
  }
  .pv {
    font-size: var(--f-sm);
    color: var(--text-2);
    width: 3.2em;
    text-align: right;
  }
  .sensor .kind {
    grid-column: 3 / -1;
    font-size: var(--f-sm);
    color: var(--text-3);
  }
  .sensor .kind.fault {
    color: var(--fault);
  }
  .presets {
    row-gap: 6px;
  }
  .chartsect {
    gap: 6px;
  }
  .mini {
    margin-top: var(--s2);
    border-radius: var(--radius-control);
    background: var(--surface-2);
    overflow: hidden;
  }
  .span {
    margin-right: var(--s2);
  }
  .chartwait {
    border-radius: 6px;
    background: var(--bg);
    border: 1px solid var(--grid);
  }
  .legend {
    row-gap: 4px;
  }
  .lg {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    border: 1px solid transparent;
    background: transparent;
    color: var(--text-2);
    font: 500 var(--f-sm) var(--font);
    padding: 2px 8px;
    border-radius: 999px;
    cursor: pointer;
  }
  .lg i {
    width: 9px;
    height: 9px;
    border-radius: 2px;
  }
  .lg[aria-pressed='false'] {
    color: var(--text-3);
    text-decoration: line-through;
  }
  .lg[aria-pressed='false'] i {
    opacity: 0.3;
  }
  .lg:hover {
    border-color: var(--border);
  }
  .editor table {
    border-collapse: collapse;
    width: 100%;
  }
  .editor th {
    text-align: left;
    font-weight: 500;
    font-size: var(--f-sm);
    color: var(--text-3);
    padding: 0 6px 4px 0;
  }
  .editor td {
    padding: 2px 6px 2px 0;
  }
  .editor td .field {
    height: 30px;
  }
  .warn {
    color: var(--warn);
  }
  /* Narrow: the power column goes, then the Off column's width. */
  @container panel (max-width: 420px) {
    .table {
      grid-template-columns: minmax(56px, 1fr) auto 68px auto;
    }
    .power {
      display: none;
    }
    .sensor .kind {
      grid-column: 3 / -1;
    }
  }
</style>
