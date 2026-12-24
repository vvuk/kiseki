<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Input shaper, read
  // only. Basic: the shaper in force per axis (`shaper` object), the last
  // measurement of one axis (`resonance.last`): when, its response plot
  // (ResonancePlot), the suggested shaper; an X/Y switch when both axes
  // have one; a link to the Calibrate tab's resonance section, where
  // measuring and applying are. Advanced: every axis with its candidates.
  // `resonance.last` is read on mount, on every new connection, on a
  // config reload (a new objects generation) and when a resonance
  // command stops running; it is kept by the daemon while the machine it
  // was measured on is up, never saved.
  import { untrack } from 'svelte';
  import ResonancePlot from '../../calibration/ResonancePlot.svelte';
  import { plotModel, responseModel } from '../../calibration/resonance-plot';
  import { lastView, leftText, oneLeft, type Axis, type LastView } from '../../calibration/resonance-view.svelte';
  import { capabilityWhy } from '../../control/capabilities';
  import { clock, dash, fmt } from '../../monitor/format';
  import type { PanelProps } from '../types';
  import type { CapabilitiesObj, DaemonObj, ResonanceLastResult, ResonanceResult, ShaperAxis, ShaperObj } from '../../api/types';
  import './calibration.css';

  let { app, objs, view, options, setOptions, size }: PanelProps = $props();

  const AX: readonly Axis[] = ['x', 'y'];
  const U = (a: Axis) => a.toUpperCase();
  const shaper = $derived(objs.get<ShaperObj>('shaper'));
  const running = $derived(objs.get<DaemonObj>('daemon')?.queue_running ?? null);
  // Why the config rules measuring an axis out (`capabilities`), or null.
  const caps = $derived(objs.get<CapabilitiesObj>('capabilities'));
  const capWhy = $derived<Record<Axis, string | null>>({ x: capabilityWhy(caps, 'resonance_x'), y: capabilityWhy(caps, 'resonance_y') });

  // ---- `resonance.last`: one read at a time; an answer to an older read
  // (before a reconnect) is dropped.
  let last = $state.raw<ResonanceLastResult | null>(null);
  let readError = $state<string | null>(null);
  let reading = $state(false);
  let token = 0;
  async function read() {
    const my = ++token;
    reading = true;
    try {
      const r = await app.client.call('resonance.last', {});
      if (my !== token) return;
      last = r;
      readError = null;
    } catch (e) {
      if (my !== token) return;
      readError = e instanceof Error ? e.message : String(e);
    } finally {
      if (my === token) reading = false;
    }
  }
  // Every new connection (a new hello) and every config generation: what
  // was shown may be old; drop it and read again.
  const generation = $derived(objs.generation);
  $effect(() => {
    const h = app.hello;
    const open = app.link === 'open';
    void generation;
    untrack(() => {
      if (!h || !open) return;
      last = null;
      void read();
    });
  });
  // A resonance command that stops running may have left a new result.
  let was: string | null = null;
  $effect(() => {
    const r = running;
    untrack(() => {
      if (was && /resonance/i.test(was) && r !== was) void read();
      was = r;
    });
  });

  const views = $derived<Record<Axis, LastView>>({ x: lastView(last?.x), y: lastView(last?.y) });
  /** The result to plot per axis: the latest, or an earlier one the
   *  daemon still holds after a failed run. */
  const resultOf = (v: LastView): ResonanceResult | null => (v.kind === 'result' ? v.result : v.kind === 'failed' ? v.older : null);
  const responseOf = (v: LastView) => (v.kind === 'failed' ? v.response : null);
  const withResult = $derived(AX.filter((a) => resultOf(views[a]) || responseOf(views[a])));
  const axis = $derived<Axis>(withResult.includes(options.axis as Axis) ? (options.axis as Axis) : (withResult[0] ?? 'x'));
  const shown = $derived(resultOf(views[axis]));
  /** What the latest run measured, when it gave no result, before an
   *  earlier run's result. */
  const response = $derived(responseOf(views[axis]));
  const model = $derived(response ? responseModel(response) : shown ? plotModel(shown) : null);
  // The plot's room: what the panel leaves after the rest of its view.
  // In basic, a panel too short for the plot with its axis shows none
  // (Advanced, or a taller panel, has it), never a squashed one.
  const plotRoom = $derived(Math.round(size.px.h - (view === 'advanced' ? 260 : 300)));
  const plotFits = $derived(view === 'advanced' || plotRoom >= 140);
  const plotH = $derived(Math.max(140, Math.min(260, plotRoom)));

  const inForce = (s: ShaperAxis | undefined): string => {
    if (!s || s.type === null) return dash;
    if (s.type === 'none') return 'none';
    return `${s.type.toUpperCase()} · ${fmt(s.frequency, 1, 'Hz')}`;
  };
  const when = (r: ResonanceResult) => `${clock(r.t_s)} after the daemon started`;
  const suggested = (r: ResonanceResult) => r.candidates[r.suggested] ?? null;
</script>

{#snippet candidateLine(r: ResonanceResult, a: Axis)}
  {@const c = suggested(r)}
  {#if c && !r.unresolved}
    <p class="sugg" data-testid={`sugg-${a}`}>
      <span class="lbl">Suggested</span>
      <b class="m">{c.shaper.toUpperCase()} · {fmt(c.frequency, 1, 'Hz')}</b>
      <span class="hint m">{oneLeft(r, c)} left · {c.passes ? 'passes' : 'does not pass'} · {fmt(c.length_ms, 1, 'ms')}</span>
    </p>
  {/if}
  {#if r.unresolved}<p class="hint warn">{r.by_magnitude ? 'Found from the height of the response alone' : 'The resonance frequency is not clear'}: none is recommended.</p>
  {:else if r.warning}<p class="hint warn" data-testid={`estimate-${a}`}>{r.warning}</p>{/if}
  {#if r.flagged && !r.unresolved}<p class="hint warn">Nothing passes the 10 % target: the least bad is suggested.</p>{/if}
{/snippet}

{#snippet axisState(a: Axis)}
  {@const v = views[a]}
  {#if capWhy[a] && (v.kind === 'unknown' || v.kind === 'none' || v.kind === 'cleared')}
    <p class="hint" data-testid={`last-${a}`}>{U(a)} cannot be measured: {capWhy[a]}</p>
  {:else if v.kind === 'unknown'}
    <p class="hint" data-testid={`last-${a}`}>{readError ? `${U(a)}: the last measurement could not be read: ${readError}` : reading ? `${U(a)}: reading the last measurement…` : `${U(a)}: ${dash}`}</p>
  {:else if v.kind === 'none'}
    <p class="hint" data-testid={`last-${a}`}>{U(a)}: no measurement since the daemon started (results are kept while the machine is up, not saved).</p>
  {:else if v.kind === 'cleared'}
    <p class="hint" data-testid={`last-${a}`}>{U(a)}: the measurement was cleared by a config reload or a reconnect: measure again.</p>
  {:else if v.kind === 'failed'}
    <p class="hint warn" data-testid={`last-${a}`}>{U(a)}: the latest run gave no result: {v.error}</p>
    {#if v.older}<p class="hint" data-testid={`older-${a}`}>An earlier result is still held, measured {when(v.older)}.</p>{/if}
  {:else}
    <p class="hint" data-testid={`last-${a}`}>{U(a)}: measured {when(v.result)} (the daemon's clock), {fmt(v.result.check.band[0], 0)} to {fmt(v.result.check.band[1], 0)} Hz.</p>
  {/if}
{/snippet}

<div class="pp cal shaper">
  <dl class="kv force" data-testid="shaper-force">
    {#each AX as a (a)}
      {@const s = shaper?.[a]}
      <div>
        <dt>{U(a)} · in force</dt>
        <dd data-testid={`force-${a}`} title={!s || s.type === null ? 'No machine up' : s.type === 'none' ? 'No input shaper on this axis' : `damping ${fmt(s.damping, 3)}`}>
          {inForce(s)}{#if view === 'advanced' && s?.type && s.type !== 'none'}<span class="hint">{` · damping ${fmt(s.damping, 3)}`}</span>{/if}
        </dd>
      </div>
    {/each}
  </dl>

  <div class="row wrap head">
    <span class="lbl grow">Last measurement</span>
    {#if withResult.length > 1}
      <div class="seg" role="radiogroup" aria-label="Axis to plot">
        {#each withResult as a (a)}
          <button role="radio" aria-checked={axis === a} onclick={() => setOptions({ ...options, axis: a })} data-testid={`axis-${a}`}>{U(a)}</button>
        {/each}
      </div>
    {/if}
  </div>

  {#if view === 'basic'}
    <!-- The plotted axis, and the other one's state when it has no plot
         of its own to switch to. -->
    {@render axisState(axis)}
    {@const other = axis === 'x' ? 'y' : 'x'}
    {#if !withResult.includes(other) && views[other].kind !== 'unknown'}{@render axisState(other)}{/if}
  {:else}
    {#each AX as a (a)}{@render axisState(a)}{/each}
  {/if}

  {#if model}
    {#if plotFits}
      <div class="plotbox" data-testid="shaper-plot">
        <ResonancePlot {model} label={response ? `${U(axis)} response: measured gain of the latest run` : `${U(axis)} response: measured gain and the predicted gain after each candidate shaper`} height={plotH} />
      </div>
    {:else}
      <p class="hint" data-testid="shaper-noplot">The plot needs a taller panel (or Advanced).</p>
    {/if}
    {#if view === 'basic' && shown && !response}{@render candidateLine(shown, axis)}{/if}
  {/if}

  {#if view === 'advanced'}
    {#each AX as a (a)}
      {@const r = resultOf(views[a])}
      {#if r}
        <div class="sect" data-testid={`cands-${a}`}>
          <span class="lbl">{U(a)} candidates{views[a].kind === 'failed' ? ' of an earlier run' : ''}</span>
          {@render candidateLine(r, a)}
          <!-- svelte-ignore a11y_no_noninteractive_tabindex -->
          <div class="scroll-cue" role="region" tabindex="0" aria-label={`${U(a)} candidates`}>
            <table class="cands m">
              <thead><tr><th scope="col">Shaper</th><th scope="col">Hz</th><th scope="col">Left</th><th scope="col">Worst</th><th scope="col">Passes</th><th scope="col">Length</th></tr></thead>
              <tbody>
                {#each r.candidates as c, i (i)}
                  <tr class:sel={i === r.suggested && !r.unresolved}>
                    <th scope="row">{c.shaper.toUpperCase()}{i === r.suggested && !r.unresolved ? ' ★' : ''}</th>
                    <td>{fmt(c.frequency, 1)}</td>
                    <td>{leftText(r, c.remaining, true)}</td>
                    <td>{leftText(r, c.worst)}</td>
                    <td>{c.passes ? 'yes' : 'no'}</td>
                    <td>{fmt(c.length_ms, 1, 'ms')}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        </div>
      {/if}
    {/each}
  {/if}

  <div class="row wrap push">
    <p class="hint grow">Measure and apply on the Calibrate tab.</p>
    <a class="btn" href="#/calibration?section=resonance" data-testid="open-calibration">Open calibration</a>
  </div>
</div>

<style>
  .head {
    min-height: 28px;
  }
  .plotbox {
    min-width: 0;
    overflow: hidden;
  }
  .sugg {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 4px var(--s2);
  }
  .cands {
    border-collapse: collapse;
    font-size: var(--f-xs);
    width: 100%;
  }
  .cands th,
  .cands td {
    padding: 3px 6px;
    text-align: right;
    white-space: nowrap;
    border-bottom: 1px solid var(--grid);
  }
  .cands th[scope='row'],
  .cands thead th:first-child {
    text-align: left;
  }
  .cands thead th {
    color: var(--text-3);
    font-weight: 500;
  }
  .cands tr.sel {
    background: var(--accent-soft);
    color: var(--accent-text);
  }
</style>
