<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The Calibrate page as one panel: one tool at a time (`tools.ts`), each
  // a sequence of steps. Switching stops nothing: what runs in a tool that
  // is not shown keeps a mark on its tab and a line with its stop. The
  // connection's chips and banners are here once, for every tool.
  // `#/calibrate?section=ID` opens a tool.
  import { onDestroy, onMount, tick, untrack } from 'svelte';
  import type { DaemonObj, MachineObj } from '../api/types';
  import BedMeshPanel from '../panels/calibration/BedMeshPanel.svelte';
  import BedRest from '../control/BedRest.svelte';
  import type { PanelProps } from '../panels/types';
  import './calib.css';
  import EddyProbe from './EddyProbe.svelte';
  import { EddyCalView } from './eddy.svelte';
  import Heaters from './Heaters.svelte';
  import { HeaterCalView } from './heater-view.svelte';
  import { recall, remember } from './last-tool';
  import LoadCell from './LoadCell.svelte';
  import Resonance from './Resonance.svelte';
  import { ResonanceView } from './resonance-view.svelte';
  import { machineKnown, runningTool, sectionOf, stopText, TOOLS, toolsOf, type ToolId } from './tools';

  const UNKNOWN_MS = 1000;

  let props: PanelProps = $props();
  const { app, objs } = $derived(props);
  // Two Calibration panels may be on a page: ids are per panel.
  const uid = $props.id();

  // The tools' own state lives as long as the page, not as long as a tool
  // is shown (an answer that arrives meanwhile is kept). Each starts when
  // its tool is first shown.
  const heaters = untrack(() => new HeaterCalView(app));
  const eddy = untrack(() => new EddyCalView(app));
  const shaper = untrack(() => new ResonanceView(app));
  onDestroy(() => {
    heaters.stop();
    eddy.stop();
    shaper.stop();
  });

  const daemon = $derived(objs.get<DaemonObj>('daemon'));
  const machine = $derived(objs.get<MachineObj>('machine'));
  const running = $derived(runningTool(objs, app));
  const tools = $derived(toolsOf(objs, running?.tool ?? null));

  // The tool to open: the address's, else the running one (once the
  // daemon's state is here), else the last one used, else the first. From
  // then on only the user switches.
  let chosen = $state<ToolId | null>(sectionOf(location.hash));
  $effect(() => {
    if (daemon && chosen === null) chosen = running?.tool ?? recall() ?? tools[0];
  });
  const current = $derived.by<ToolId>(() => {
    const want = chosen ?? recall();
    return want && tools.includes(want) ? want : tools[0];
  });
  const missing = $derived(daemon && chosen && !tools.includes(chosen) ? chosen : null);
  /** No machine to say whether the config has the tool asked for. */
  const waiting = $derived(missing !== null && !machineKnown(objs));
  // A line that may be anything: shown once it has run for a second, so
  // that short ones do not flash by.
  let unknown = $state(false);
  const isUnknown = $derived(running !== null && running.tool === null);
  $effect(() => {
    unknown = false;
    if (!isUnknown) return;
    const t = setTimeout(() => (unknown = true), UNKNOWN_MS);
    return () => clearTimeout(t);
  });
  const elsewhere = $derived(running && running.tool !== current && (running.tool !== null || unknown) ? running : null);
  $effect(() => {
    const id = current;
    untrack(() => {
      if (id === 'heaters') heaters.start();
      else if (id === 'eddy-probe') eddy.start();
      else if (id === 'input-shaper') shaper.start();
    });
  });

  function open(id: ToolId) {
    chosen = id;
    remember(id);
    // An address naming another tool would bring that one back on a reload.
    const h = location.hash;
    if (sectionOf(h) !== null) history.replaceState(history.state, '', h.replace(/([?&])section=[^&]*&?/, '$1').replace(/[?&]$/, ''));
  }
  onMount(() => {
    const f = () => {
      const id = sectionOf(location.hash);
      if (id) {
        chosen = id;
        remember(id);
      }
    };
    addEventListener('hashchange', f);
    return () => removeEventListener('hashchange', f);
  });

  let strip = $state<HTMLElement | null>(null);
  async function keys(e: KeyboardEvent) {
    const i = tools.indexOf(current);
    const to = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tools.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    open(tools[(to + tools.length) % tools.length]);
    await tick();
    strip?.querySelector<HTMLElement>('[aria-selected="true"]')?.focus();
  }
  const label = (id: ToolId) => TOOLS.find((t) => t.id === id)!.label;
</script>

<div class="pp calib" data-testid="calibration">
  <div class="tabs" role="tablist" aria-label="Calibration tools" bind:this={strip}>
    {#each tools as id (id)}
      <button
        role="tab"
        id={`${uid}-tab-${id}`}
        aria-selected={id === current}
        aria-controls={`${uid}-tool`}
        tabindex={id === current ? 0 : -1}
        onclick={() => open(id)}
        onkeydown={keys}
        data-testid={`tool-${id}`}>{label(id)}{#if running?.tool === id}<span class="dot" title="Running"></span><span class="sr">, running</span>{/if}</button
      >
    {/each}
  </div>

  <div class="chips">
    <span class="chip {app.link === 'open' ? 'ok' : 'warn'}">{app.link === 'open' ? 'connected' : app.link === 'reconnecting' ? `daemon away (attempt ${app.attempt})` : 'connecting'}</span>
    {#if daemon}<span class="chip">{daemon.summary}</span>{/if}
    {#if machine?.state}<span class="chip">{machine.state}</span>{/if}
    {#if !app.panelsLive}<span class="chip warn" role="status" title={app.staleWhy ?? ''}>values not live</span>{/if}
  </div>
  {#if app.problem}<p class="banner" role="alert">{app.problem}</p>{/if}
  {#if app.link === 'reconnecting'}<p class="banner warn" role="status" data-testid="away">No connection to the printer.</p>{/if}
  {#if elsewhere}
    {@const r = elsewhere}
    {@const s = stopText(r)}
    <div class="banner note row" role="status" data-testid="elsewhere">
      <span class="grow">{#if r.tool}<strong>{label(r.tool)}</strong>{/if}{r.tool ? ': ' : ''}{r.text}{r.stop === 'machine.abort' ? ' runs' : ''}.{s.after ? ' ' : ''}<span class="muted">{s.after}</span></span>
      {#if r.tool}{@const to = r.tool}<button class="btn" onclick={() => open(to)} data-testid="elsewhere-show">Show</button>{/if}
      <button class="btn danger" disabled={app.link !== 'open'} onclick={() => void app.run(r.stop, {})} data-testid="elsewhere-stop">{s.label}</button>
    </div>
  {/if}
  {#if missing}<p class="muted" role="status" data-testid="missing">{waiting ? `Waiting for the printer: it has not said yet whether it has the tool "${label(missing)}".` : `This printer's config has no ${label(missing).toLowerCase()}.`}</p>{/if}
  {#if current !== 'heaters'}<BedRest {app} {objs} />{/if}

  <div class="stack" role="tabpanel" id={`${uid}-tool`} aria-labelledby={`${uid}-tab-${current}`} data-testid="tool">
    {#if waiting}<!-- The tool shows when the machine is there. -->
    {:else if current === 'heaters'}<Heaters view={heaters} />
    {:else if current === 'eddy-probe'}<EddyProbe view={eddy} />
    {:else if current === 'load-cell'}<LoadCell {app} {objs} {running} />
    {:else if current === 'bed-mesh'}<BedMeshPanel {...props} guided={{ running: running?.tool === 'bed-mesh' ? running.text : null }} />
    {:else}<Resonance view={shaper} />{/if}
  </div>
</div>

<style>
  .tabs {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
  }
  .tabs button {
    font: inherit;
    border: 1px solid var(--border);
    background: transparent;
    border-radius: 6px;
    padding: var(--s1) var(--s3);
    min-height: 34px;
    color: var(--text-2);
    cursor: pointer;
    white-space: nowrap;
  }
  .tabs button:hover {
    background: var(--surface-2);
  }
  .tabs button[aria-selected='true'] {
    background: var(--accent-soft);
    border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
    color: var(--accent-text);
    font-weight: 600;
  }
  .dot {
    display: inline-block;
    width: 8px;
    height: 8px;
    margin-left: var(--s2);
    border-radius: 50%;
    background: var(--warn);
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  /* Fingers: 44 px on a coarse pointer. */
  @media (pointer: coarse) {
    .tabs button {
      min-height: 44px;
    }
  }
</style>
