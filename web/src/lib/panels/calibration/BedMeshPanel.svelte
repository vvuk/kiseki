<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Bed mesh. Basic: the
  // mesh held (`mesh` object) as a height map seen from above (min Y at
  // the bottom), coloured on a scale diverging around 0 mm (mesh-scale.ts),
  // each point's height on hover and keyboard focus (one tab stop, arrows
  // move) and in the cell when it is large enough; the range, highest,
  // lowest, points, fade, whether it is in force; Measure
  // (`BED_MESH_CALIBRATE`) and Level Z (`Z_TILT_ADJUST`), both asking
  // first, both needing X, Y and Z homed (the daemon refuses otherwise:
  // Home all is offered). Advanced: mean and RMS from plane, where the
  // mesh is zero, Clear (`BED_MESH_CLEAR`), the points as a table, the
  // mesh correction applied at the toolhead now. Measure and Level Z
  // follow `capabilities.bed_mesh` and `.z_tilt`: when the config rules one
  // out it is disabled with the daemon's reason shown. The console lines are
  // idle only (the job's allow-list), disabled with the reason. Nothing
  // is polled: the `mesh` object follows the daemon.
  import AskLine from '../../control/AskLine.svelte';
  import { Ask } from '../../control/ask.svelte';
  import BedRest from '../../control/BedRest.svelte';
  import { bedText, homeAsk } from '../../control/homing';
  import { capabilityWhy } from '../../control/capabilities';
  import { reasons, stateWhy } from '../../control/controls';
  import { dash, fmt } from '../../monitor/format';
  import { cssVar, theme } from '../../theme.svelte';
  import LockLine from '../printing/LockLine.svelte';
  import LockMark from '../printing/LockMark.svelte';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { CapabilitiesObj, DaemonObj, MachineObj, MeshObj, Summary, ToolheadObj } from '../../api/types';
  import { cellShowsValue, inkOn, meshFigures, meshScale, pointLabel, posMm, signedMm, type MeshPoint } from './mesh-scale';
  import Steps, { type Done } from '../../calibration/Steps.svelte';
  import { HALTING, stopText } from '../../calibration/tools';
  import './calibration.css';

  /** `guided`: the Calibrate page's bed mesh tool, the same content as
   *  steps; `running`: what of it runs now (`calibration/tools.ts`). */
  let { app, objs, view, guided = null }: PanelProps & { guided?: { running: string | null } | null } = $props();
  const uid = $props.id();

  const daemon = $derived(objs.get<DaemonObj>('daemon'));
  const summary = $derived<Summary | null>(daemon?.summary ?? null);
  const blocked = $derived(stateWhy(app));
  const why = $derived(reasons(blocked, summary));
  const meshObj = $derived(objs.get<MeshObj>('mesh'));
  const mesh = $derived(meshObj?.mesh ?? null);
  const homed = $derived(objs.get<ToolheadObj>('toolhead')?.homed ?? null);
  const caps = $derived(objs.get<CapabilitiesObj>('capabilities'));
  /** Why the config rules the action out (`capabilities`), or null. */
  const capWhy = $derived<Record<Key, string | null>>({ measure: capabilityWhy(caps, 'bed_mesh'), tilt: capabilityWhy(caps, 'z_tilt') });
  const correction = $derived(objs.get<MachineObj>('machine')?.mesh_correction ?? null);
  const fig = $derived(mesh ? meshFigures(mesh) : null);

  // ---- The colour scale, from the theme (read again on a scheme change).
  const ends = $derived.by(() => {
    void theme.version;
    return { low: cssVar('--cool'), mid: cssVar('--surface-2'), high: cssVar('--hot'), inks: [cssVar('--text'), cssVar('--bg')] };
  });
  const scale = $derived(fig ? meshScale(fig.lowest?.z ?? 0, fig.highest?.z ?? 0, ends) : null);
  const legend = $derived(scale ? `linear-gradient(to right, ${scale.stops(9).join(', ')})` : '');

  // ---- The map: rows drawn from the highest Y down, so row 0 (min Y) is
  // at the bottom, as the bed is seen from above.
  const rowsTopDown = $derived(fig ? Array.from({ length: fig.ny }, (_, k) => fig.ny - 1 - k) : []);
  let gridEl = $state<HTMLDivElement | null>(null);
  let gridW = $state(0);
  let gridH = $state(0);
  // The grid's size (for values in the cells), where the browser can say.
  $effect(() => {
    const el = gridEl;
    if (!el || typeof ResizeObserver !== 'function') return;
    const ro = new ResizeObserver(() => {
      gridW = el.clientWidth;
      gridH = el.clientHeight;
    });
    ro.observe(el);
    return () => ro.disconnect();
  });
  const inCell = $derived(fig ? cellShowsValue(gridW / Math.max(1, fig.nx), gridH / Math.max(1, fig.ny)) : false);
  /** The point under the pointer, and the one with the roving focus. */
  let hover = $state<{ i: number; j: number } | null>(null);
  let cursor = $state<{ i: number; j: number } | null>(null);
  let focused = $state(false);
  const at = (i: number, j: number): MeshPoint | null => {
    const z = mesh?.z[j]?.[i];
    return fig && z !== undefined ? { i, j, x: fig.xs[i], y: fig.ys[j], z } : null;
  };
  // The roving focus stays inside the mesh (a new mesh may be smaller).
  const home = $derived(fig ? { i: Math.min(cursor?.i ?? 0, fig.nx - 1), j: Math.min(cursor?.j ?? fig.ny - 1, fig.ny - 1) } : { i: 0, j: 0 });
  const shown = $derived(hover ? at(hover.i, hover.j) : focused ? at(home.i, home.j) : null);

  function move(e: KeyboardEvent) {
    if (!fig) return;
    let { i, j } = home;
    switch (e.key) {
      case 'ArrowLeft':
        i--;
        break;
      case 'ArrowRight':
        i++;
        break;
      case 'ArrowUp':
        j++; // drawn Y up
        break;
      case 'ArrowDown':
        j--;
        break;
      case 'Home':
        i = 0;
        break;
      case 'End':
        i = fig.nx - 1;
        break;
      default:
        return;
    }
    e.preventDefault();
    cursor = { i: Math.max(0, Math.min(fig.nx - 1, i)), j: Math.max(0, Math.min(fig.ny - 1, j)) };
    gridEl?.querySelector<HTMLElement>(`[data-i="${cursor.i}"][data-j="${cursor.j}"]`)?.focus();
  }

  // ---- Actions: console lines (idle only), Measure and Z tilt need X, Y
  // and Z homed (`NotHomed` from the daemon otherwise).
  type Key = 'measure' | 'tilt';
  const busyLine = $derived(app.isBusy('gcode.run'));
  const homing = $derived(app.isBusy('machine.home'));
  const unhomed = $derived(homed ? (['x', 'y', 'z'] as const).filter((a) => !homed[a]).map((a) => a.toUpperCase()) : []);
  const homeWhy = $derived(
    !why.tuneLine && !homed
      ? 'No toolhead: the printer serves none'
      : !why.tuneLine && unhomed.length
        ? `${unhomed.join(', ')} not homed: measuring and levelling need X, Y and Z homed`
        : null,
  );
  const ids = $derived({ lock: `${uid}-lock`, homed: `${uid}-homed`, measure: `${uid}-cap-measure`, tilt: `${uid}-cap-tilt` });
  const LINES: Record<Key, string> = { measure: 'BED_MESH_CALIBRATE', tilt: 'Z_TILT_ADJUST' };
  // Another client's (or this page's earlier) mesh, tilt or homing runs:
  // a second one would only queue behind it.
  const running = $derived(daemon?.queue_running ? `${daemon.queue_running} is running` : app.isBusy('machine.force_move') ? 'Z is being lifted' : null);
  const actWhy = (k: Key): string | null => why.tuneLine ?? capWhy[k] ?? commonWhy;
  const commonWhy = $derived(homeWhy ?? running ?? (busyLine ? 'A console line is being sent' : homing ? 'Homing is running' : null));
  const clearWhy = $derived(why.tuneLine ?? running ?? (!mesh ? 'No mesh is held' : busyLine ? 'A console line is being sent' : null));
  const describedBy = $derived(why.tuneLine ? ids.lock : homeWhy ? ids.homed : undefined);
  const pointsText = $derived(fig ? `${fig.nx} × ${fig.ny}` : null);
  const ASKS = $derived<Record<Key, string>>({
    measure: `Measure the bed mesh? The toolhead moves over the whole bed and probes every point of the config's mesh${pointsText ? ` (the mesh held has ${pointsText})` : ''}; the new mesh replaces the one held.`,
    tilt: 'Level Z? The Z motors move to level the bed, each by its own correction, then Z is homed again.',
  });
  // This copy's own question; withdrawn when its action stops being possible.
  // `home`: homing after the nozzle was said to rest on the bed.
  const pressed = $derived(app.onBed.text !== null);
  const ask = new Ask<null>((k) => (k === 'home' ? homeAllWhy === null && pressed : actWhy(k as Key) === null));
  function homeAll() {
    if (homeAllWhy !== null) return;
    if (pressed) ask.arm('home', null);
    else void app.run('machine.home', { axes: [] });
  }
  function homeAnyway() {
    if (homeAllWhy === null && ask.take('home')) void app.run('machine.home', { axes: [] });
  }
  function arm(k: Key) {
    if (actWhy(k) !== null) return;
    ask.arm(k, null);
  }
  function confirm(k: Key) {
    if (actWhy(k) !== null || !ask.take(k)) return;
    void app.run('gcode.run', { line: LINES[k] });
  }
  function clear() {
    if (clearWhy !== null) return;
    void app.run('gcode.run', { line: 'BED_MESH_CLEAR' });
  }

  // ---- The steps of the guided form. Whether Z was levelled is read from
  // the console and the motors' log: levelled since they last went off.
  const levelled = $derived.by(() => {
    const at = app.console.filter((r) => !r.error && /^\s*Z_TILT_ADJUST\b/i.test(r.line)).at(-1)?.t_s ?? null;
    const off = app.events.filter((e) => e.motors?.change === 'disabled' || e.motors?.change === 'faulted').at(-1)?.t_s ?? -Infinity;
    return at !== null && at > off;
  });
  type StepId = 'home' | 'tilt' | 'measure' | 'mesh';
  const STEP_TITLE: Record<StepId, string> = { home: 'Home all axes', tilt: 'Level Z', measure: 'Measure', mesh: 'The mesh' };
  const steps = $derived<StepId[]>(capWhy.tilt ? ['home', 'measure', 'mesh'] : ['home', 'tilt', 'measure', 'mesh']);
  const stepNow = $derived.by<StepId>(() => {
    if (guided?.running) return /tilt|level/i.test(guided.running) && steps.includes('tilt') ? 'tilt' : 'measure';
    if (mesh) return 'mesh';
    if (unhomed.length || !homed) return 'home';
    return steps.includes('tilt') && !levelled ? 'tilt' : 'measure';
  });
  /** The running operation's own lines: those after the last answered line. */
  const progress = $derived.by(() => {
    const since = app.console.at(-1)?.t_s ?? -Infinity;
    return app.events.filter((e) => (e.progress === 'bed-mesh' || e.progress === 'z-tilt') && e.t_s > since).map((e) => e.message.replace(/^((bed-mesh|z-tilt): )+/, ''));
  });
  const lastFailed = $derived(app.console.filter((r) => /^\s*(BED_MESH_CALIBRATE|Z_TILT_ADJUST)\b/i.test(r.line)).at(-1)?.error ?? null);
  const homeAllWhy = $derived(why.move ?? running ?? (homing ? 'Homing is running' : null));
  const done = $derived(steps.map((k): Done => (k === 'home' ? (unhomed.length || !homed ? 'open' : null) : k === 'tilt' && !levelled ? false : null)));
  const HALT = stopText(HALTING);
</script>

{#snippet act(k: Key, label: string, primary: boolean)}
  <button
    class="btn"
    class:primary={primary && !pressed}
    disabled={actWhy(k) !== null}
    aria-describedby={capWhy[k] ? ids[k] : actWhy(k) ? describedBy : undefined}
    aria-expanded={ask.is(k)}
    title={actWhy(k) ?? `${LINES[k]} (asks first)`}
    onclick={() => arm(k)}
    data-testid={`mesh-${k}`}>{label}…</button
  >
{/snippet}

{#snippet held()}
  {#if !meshObj}
    <p class="cal-empty" data-testid="mesh-absent">{blocked ? `Bed mesh: ${blocked}.` : 'The bed mesh is not served yet: waiting for the daemon’s values.'}</p>
  {:else if !mesh || !fig || !scale}
    <div class="cal-empty" data-testid="mesh-none">
      <p class="big">No bed mesh held</p>
      <p class="hint">Measure mesh probes the bed at the config's mesh points and applies the result; until then moves are not corrected for the bed's shape.</p>
    </div>
  {:else}
    <div class="body">
      <figure class="map" aria-labelledby={`${uid}-cap`}>
        <div class="ylab m" aria-hidden="true"><span>Y {posMm(mesh.max[1])}</span><span>Y {posMm(mesh.min[1])}</span></div>
        <div
          class="grid"
          role="grid"
          tabindex="-1"
          aria-label={`Bed mesh, ${fig.nx} by ${fig.ny} points, seen from above: X from ${posMm(mesh.min[0])} to ${posMm(mesh.max[0])} mm left to right, Y from ${posMm(mesh.min[1])} mm at the bottom to ${posMm(mesh.max[1])} mm at the top`}
          style:grid-template-columns={`repeat(${fig.nx}, minmax(0, 1fr))`}
          style:grid-template-rows={`repeat(${fig.ny}, minmax(0, 1fr))`}
          bind:this={gridEl}
          onkeydown={move}
          onfocusin={() => (focused = true)}
          onfocusout={() => (focused = false)}
          onmouseleave={() => (hover = null)}
          data-testid="mesh-grid"
        >
          {#each rowsTopDown as j (j)}
            <div class="row-r" role="row">
              {#each mesh.z[j] as z, i (i)}
                {@const bg = scale.color(z)}
                {@const p = { x: fig.xs[i], y: fig.ys[j], z }}
                <div
                  class="cell"
                  class:on={shown?.i === i && shown?.j === j}
                  role="gridcell"
                  tabindex={home.i === i && home.j === j ? 0 : -1}
                  aria-label={pointLabel(p)}
                  title={pointLabel(p)}
                  style:background={bg}
                  style:color={inkOn(bg, ends.inks)}
                  style:--halo={ends.inks.find((k) => k !== inkOn(bg, ends.inks))}
                  onmouseenter={() => (hover = { i, j })}
                  onpointerup={() => ((hover = { i, j }), (cursor = { i, j }))}
                  onfocus={() => (cursor = { i, j })}
                  data-i={i}
                  data-j={j}
                  data-z={z}
                  data-testid="mesh-cell"
                >
                  {#if inCell}<span class="m">{signedMm(z, 2)}</span>{/if}
                </div>
              {/each}
            </div>
          {/each}
        </div>
        <div class="xlab m" aria-hidden="true"><span>X {posMm(mesh.min[0])}</span><span>X {posMm(mesh.max[0])} mm</span></div>
        <figcaption id={`${uid}-cap`} class="readout" class:m={!!shown} data-testid="mesh-readout">{shown ? pointLabel(shown) : 'Seen from above, front (min Y) at the bottom. Tap, hover or focus a point for its height.'}</figcaption>
      </figure>

      <div class="side">
        <div class="range">
          <span class="lbl">Range</span>
          <span class="rv m" data-testid="mesh-range">{fmt(fig.range, 3)}<small>mm</small></span>
        </div>
        <div class="legend" data-testid="mesh-legend">
          <div class="bar" style:background={legend}></div>
          <div class="ticks m"><span data-testid="legend-min">{signedMm(-scale.span)}</span><span>0</span><span data-testid="legend-max">{signedMm(scale.span)}</span></div>
        </div>
        <dl class="kv extra">
          <div><dt>Highest</dt><dd data-testid="mesh-highest" title={fig.highest ? `at X ${posMm(fig.highest.x)}, Y ${posMm(fig.highest.y)}` : ''}>{signedMm(fig.highest?.z)} mm</dd></div>
          <div><dt>Lowest</dt><dd data-testid="mesh-lowest" title={fig.lowest ? `at X ${posMm(fig.lowest.x)}, Y ${posMm(fig.lowest.y)}` : ''}>{signedMm(fig.lowest?.z)} mm</dd></div>
          <div><dt>Points</dt><dd data-testid="mesh-points">{fig.nx} × {fig.ny}</dd></div>
          <div><dt>Fade</dt><dd data-testid="mesh-fade" title="The correction fades out over this logical Z range">Z {posMm(mesh.fade[0])} to {posMm(mesh.fade[1])} mm</dd></div>
          {#if view === 'advanced'}
            <div><dt>Mean</dt><dd data-testid="mesh-mean">{signedMm(mesh.stats.mean)} mm</dd></div>
            <div><dt>RMS from plane</dt><dd data-testid="mesh-rms">{fmt(mesh.stats.rms_from_plane, 3)} mm</dd></div>
            <div><dt>Zero at</dt><dd title="The nozzle position where the mesh is zero, and what was subtracted to make it so">X {posMm(mesh.reference[0])}, Y {posMm(mesh.reference[1])} ({signedMm(mesh.shift)} mm)</dd></div>
          {/if}
        </dl>
        <p class="hint extra" data-testid="mesh-active">
          <span class="pp-chip" style:--c={mesh.active ? 'var(--state-idle)' : 'var(--state-warn)'}>{mesh.active ? 'In force' : 'Held, not in force'}</span>
          {mesh.active ? '' : ' An axis is not homed.'}
        </p>
      </div>
    </div>
  {/if}
{/snippet}

{#snippet asking()}
    {#if ask.key === 'measure' || ask.key === 'tilt'}
      {@const k = ask.key as Key}
      <AskLine text={bedText(app, ASKS[k])} yes={k === 'measure' ? 'Measure' : 'Level Z'} onyes={() => confirm(k)} onno={() => ask.withdraw()} danger={false} testid={`mesh-ask-${k}`} />
    {:else if ask.key === 'home'}
      {@const q = homeAsk(app, [])}
      <AskLine text={q.text} yes={q.yes} no="Cancel" onyes={homeAnyway} onno={() => ask.withdraw()} testid="mesh-ask-home" />
    {/if}
{/snippet}

{#snippet locks()}
    <LockLine reason={why.tuneLine} id={ids.lock} testid="mesh-lock" prefix="Measure and level" />
    {#if capWhy.measure}<p class="pp-lockline" id={ids.measure} data-testid="mesh-cap-measure">Measure mesh: {capWhy.measure}</p>{/if}
    {#if capWhy.tilt}<p class="pp-lockline" id={ids.tilt} data-testid="mesh-cap-tilt">Level Z: {capWhy.tilt}</p>{/if}
{/snippet}

{#snippet actions()}
  <div class="acts">
    {#if !guided}<BedRest {app} {objs} />{/if}
    {@render locks()}
    {#if homeWhy && !(capWhy.measure && capWhy.tilt)}
      <div class="row wrap">
        <p class="pp-lockline grow" id={ids.homed} data-testid="mesh-homed">{homeWhy}</p>
        {#if homed}<button class="btn sm" disabled={homeAllWhy !== null} title={homeAllWhy ?? 'Home every axis'} onclick={homeAll} data-testid="mesh-home">Home all{pressed ? '…' : ''}</button>{/if}
      </div>
    {/if}
    <div class="row wrap btns">
      {@render act('measure', guided ? 'Measure again' : 'Measure mesh', true)}
      {@render act('tilt', 'Level Z (tilt)', false)}
      {#if view === 'advanced' || guided}
        <button class="btn ghost" disabled={clearWhy !== null} aria-describedby={why.tuneLine ? ids.lock : undefined} title={clearWhy ?? 'BED_MESH_CLEAR: drop the mesh held'} onclick={clear} data-testid="mesh-clear">Clear mesh</button>
      {/if}
    </div>
    {@render asking()}
    {#if daemon?.queue_running}<p class="hint" data-testid="mesh-running">Running now: {daemon.queue_running}</p>{/if}
  </div>
{/snippet}

<Aside>
  <LockMark reason={why.tuneLine} testid="mesh-mark" />
</Aside>

{#if guided}
  <div class="pp cal mesh adv guided">
    <Steps titles={steps.map((k) => STEP_TITLE[k])} current={steps.indexOf(stepNow) + 1} running={!!guided.running} {done}>
      {#if lastFailed && !guided.running}<p class="banner warn" role="status" data-testid="mesh-failed">The last run failed: {lastFailed}</p>{/if}
      {#if guided.running}
        <p data-testid="mesh-progress" class="mono" aria-live="polite">{progress.at(-1) ?? 'Waiting for the first line.'}</p>
        {#if progress.length > 1}<details><summary>All lines</summary><pre class="out">{progress.join('\n')}</pre></details>{/if}
        <div class="row"><button class="btn danger big" disabled={app.link !== 'open'} onclick={() => void app.run('machine.abort', {})} data-testid="mesh-stop">{HALT.label}</button></div>
        <p class="muted" data-testid="mesh-stop-after">{HALT.after}</p>
      {:else if stepNow === 'mesh'}
        {@render held()}
        {@render actions()}
      {:else if stepNow === 'home'}
        <p>{steps.includes('tilt') ? 'Levelling and measuring need' : 'Measuring needs'} X, Y and Z homed. Clear the bed first.</p>
        {@render locks()}
        <div class="row"><button class="btn big" class:primary={!pressed} disabled={homeAllWhy !== null} title={homeAllWhy ?? 'Home every axis'} onclick={homeAll} data-testid="mesh-home">Home all{pressed ? '…' : ''}</button></div>
        {@render asking()}
        {#if homeAllWhy && !why.tuneLine}<p class="muted">{homeAllWhy}</p>{/if}
      {:else}
        <p>{stepNow === 'tilt' ? 'The Z motors move to level the bed, then Z is homed again. Do it first: the mesh then only has to correct the bed’s shape.' : 'The toolhead probes the bed at every point of the config’s mesh. The mesh is in force at once, until the printer restarts.'}</p>
        {@render locks()}
        {#if commonWhy && !why.tuneLine}<p class="muted" id={ids.homed}>{commonWhy}</p>{/if}
        <div class="row">
          {#if stepNow === 'tilt'}{@render act('tilt', 'Level Z', true)}{@render act('measure', 'Skip: measure mesh', false)}{:else}{@render act('measure', 'Measure mesh', true)}{#if steps.includes('tilt')}{@render act('tilt', 'Level Z again', false)}{/if}{/if}
        </div>
        {@render asking()}
      {/if}
    </Steps>
  </div>
{:else}
<div class="pp cal mesh" class:adv={view === 'advanced'}>
  {@render held()}

  {@render actions()}

  {#if view === 'advanced'}
    {#if mesh && fig}
      <div class="sect">
        <span class="lbl">Points, mm (rows by Y, top row the highest Y)</span>
        <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
        <div class="tablewrap scroll-cue" role="region" tabindex="0" aria-label="Mesh points">
          <table class="pts m" data-testid="mesh-table">
            <thead>
              <tr><th scope="col">Y \ X</th>{#each fig.xs as x, i (i)}<th scope="col">{posMm(x)}</th>{/each}</tr>
            </thead>
            <tbody>
              {#each rowsTopDown as j (j)}
                <tr>
                  <th scope="row">{posMm(fig.ys[j])}</th>
                  {#each mesh.z[j] as z, i (i)}<td data-testid="mesh-td" data-i={i} data-j={j}>{signedMm(z)}</td>{/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </div>
      </div>
    {/if}
    <div class="sect" data-testid="mesh-correction">
      <span class="lbl">Correction at the toolhead now</span>
      {#if correction}
        <dl class="kv">
          <div><dt>At</dt><dd>X {fmt(correction.x, 2)}, Y {fmt(correction.y, 2)}</dd></div>
          <div><dt>Mesh there</dt><dd data-testid="corr-mesh">{signedMm(correction.mesh)} mm</dd></div>
          <div><dt>Fade factor</dt><dd>{fmt(correction.fade, 2)}</dd></div>
          <div><dt>Logical Z</dt><dd>{fmt(correction.logical_z, 3)} mm</dd></div>
          <div><dt>Motor Z</dt><dd data-testid="corr-motor">{fmt(correction.motor_z, 3)} mm</dd></div>
        </dl>
        <p class="hint">Motor Z = logical Z + mesh × fade: the motors follow the bed's height under the nozzle, fully below the fade start, not at all above its end.</p>
      {:else}
        <p class="hint">{dash} No correction applied now (no mesh in force, or no machine).</p>
      {/if}
    </div>
  {/if}
</div>
{/if}

<style>
  .mesh {
    gap: var(--s3);
  }
  /* A figure wraps rather than ending in "…" (the side column is narrow). */
  .mesh :global(.kv dd) {
    white-space: normal;
    overflow: visible;
    text-overflow: clip;
    overflow-wrap: anywhere;
  }
  .body {
    display: flex;
    gap: var(--s4);
    flex: 1 1 auto;
    min-height: 0;
  }
  .adv .body {
    flex: none;
    min-height: 260px;
  }
  .guided .body {
    min-height: 340px;
  }
  .map {
    margin: 0;
    flex: 1 1 60%;
    min-width: 0;
    min-height: 0;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    grid-template-rows: minmax(0, 1fr) auto auto;
    gap: 2px 6px;
  }
  .ylab {
    grid-row: 1;
    grid-column: 1;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    font-size: var(--f-xs);
    color: var(--text-3);
    white-space: nowrap;
  }
  .grid {
    grid-row: 1;
    grid-column: 2;
    display: grid;
    gap: 2px;
    min-height: 96px;
    border-radius: 6px;
    overflow: hidden;
    outline: none;
  }
  .row-r {
    display: contents;
  }
  .cell {
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 0;
    min-height: 0;
    font-size: var(--f-xs);
    font-weight: 600;
    /* Mid-scale cells are mid-grey to both inks: a halo of the other ink
       keeps the number legible there. */
    text-shadow:
      0 0 2px var(--halo, transparent),
      0 0 1px var(--halo, transparent);
    cursor: crosshair;
    outline: none;
  }
  .cell.on,
  .cell:focus-visible {
    box-shadow: inset 0 0 0 2px var(--text);
  }
  .xlab {
    grid-row: 2;
    grid-column: 2;
    display: flex;
    justify-content: space-between;
    font-size: var(--f-xs);
    color: var(--text-3);
  }
  .readout {
    grid-row: 3;
    grid-column: 1 / -1;
    font-size: var(--f-sm);
    color: var(--text-2);
    min-height: 1.4em;
    /* Wraps (never "Hov…"). */
    overflow-wrap: anywhere;
  }
  .side {
    flex: 0 1 220px;
    min-width: 170px;
    display: flex;
    flex-direction: column;
    gap: var(--s2);
  }
  .range {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .rv {
    font-size: 24px;
    font-weight: 600;
  }
  .rv small {
    margin-left: 4px;
    font-size: 14px;
    color: var(--text-2);
    font-weight: 500;
  }
  .legend .bar {
    height: 10px;
    border-radius: 5px;
  }
  .legend .ticks {
    display: flex;
    justify-content: space-between;
    font-size: var(--f-xs);
    color: var(--text-3);
    margin-top: 2px;
  }
  .btns .btn {
    flex: 1 1 auto;
  }
  .tablewrap {
    overflow: auto;
    max-height: 320px;
  }
  .pts {
    border-collapse: collapse;
    font-size: var(--f-xs);
  }
  .pts th,
  .pts td {
    padding: 2px 6px;
    text-align: right;
    white-space: nowrap;
    border-bottom: 1px solid var(--grid);
  }
  .pts th {
    color: var(--text-3);
    font-weight: 500;
  }
  /* Narrow: the side column under the map. */
  @container panel (max-width: 520px) {
    .body {
      flex-direction: column;
    }
    .map {
      flex: 1 1 auto;
      min-height: 150px;
    }
    .guided .map {
      min-height: 320px;
    }
    .side {
      flex: none;
      min-width: 0;
    }
    .range {
      flex-direction: row;
      align-items: baseline;
      justify-content: space-between;
    }
    .rv {
      font-size: 18px;
    }
  }
  /* The smallest sizes: the map and the range only. */
  @container panel (max-width: 400px) and (max-height: 420px) {
    .mesh:not(.adv) .extra,
    .mesh:not(.adv) .acts {
      display: none;
    }
  }
</style>
