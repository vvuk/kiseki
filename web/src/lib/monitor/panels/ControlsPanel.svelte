<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Monitor controls: the feed's state, the job as the telemetry stream
  // says it, in a replay also the machine's state (live, the top bar's
  // pill has it), and the time view of this tab: the window, pause,
  // zoom out and back, the devices shown. Every monitor panel on the tab
  // follows them; the keys (1-4, space, -, Esc) do the same.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { clock, dash, fmt, pct } from '../format';
  import { WINDOWS } from '../view.svelte';
  import { Bits, useMonitor } from './bits.svelte';

  let { app, view: pv }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app, true));
  const b = new Bits(view);
  const meta = $derived.by(() => {
    void view.tick;
    void view.link;
    return { monitor: view.store.monitor, dropped: view.store.dropped };
  });
  const stateTone = $derived(!b.last ? 'muted' : /fault|shut/.test(b.last.state) ? 'fault' : /fail|cancel/.test(b.last.job?.state ?? '') ? 'warn' : 'ok');
</script>

<div class="mon ctl" data-monitor-tab={tab} data-testid="monitor-controls">
  <!-- The controls first: in a short panel the status gives way, never them. -->
  <div class="toolbar" role="toolbar" aria-label="Monitor time view">
    <div class="seg" role="group" aria-label="Time window">
      {#each WINDOWS as w, n (w.label)}
        <button aria-pressed={!view.zoom && view.windowS === w.s} onclick={() => view.setWindow(w.s)} title="Window {w.label} (key {n + 1})" data-testid="monitor-window">{w.label}</button>
      {/each}
    </div>
    <button class="btn" aria-pressed={view.paused} onclick={() => view.togglePause()} title="Freeze the charts; data keeps arriving (space)" data-testid="monitor-pause">
      {view.paused ? 'Resume' : 'Pause'}
    </button>
    <button class="btn" onclick={() => view.zoomOut()} title="Zoom out (key -)">Zoom out</button>
    {#if view.zoom}
      <button class="btn" onclick={() => view.resetZoom()} title="Back to the live window (Esc)" data-testid="monitor-reset-zoom">Reset zoom</button>
    {/if}
    {#if b.devs.length}
      <div class="devs" role="group" aria-label="Devices shown">
        {#each b.devs as { d, i } (i)}
          <button class="dev" aria-pressed={!view.hidden.includes(i)} onclick={() => view.toggleDevice(i)} style:--c={`var(--dev-${i % 6})`} title="{d.board} over {d.link}">
            <span class="sw" aria-hidden="true"></span>{d.name}
          </button>
        {/each}
      </div>
    {/if}
    <span class="hint">
      {#if view.paused}<b class="paused">Paused</b> · data keeps arriving ·{/if}
      {#if view.loading}Loading history…{:else if view.note}{view.note}{:else if view.zoom}Zoomed {clock(view.zoom[0])} – {clock(view.zoom[1])}{:else}Drag across a chart to zoom{/if}
      {#if meta.monitor?.dropped}<span class="dropped num" title="Gaps in the tap's sequence as the monitor received it"> · {meta.monitor.dropped} snapshots missing (tap)</span>{/if}
      {#if meta.dropped}<span class="dropped num" title="Live snapshots that did not reach this page"> · {meta.dropped} lost on the way to this page</span>{/if}
    </span>
  </div>
  <div class="status">
    <div class="who">
      <span class="conn {b.conn.tone}" title={b.conn.detail} role="status" data-testid="monitor-conn">
        <span class="dot" aria-hidden="true"></span>{b.conn.label}
      </span>
      {#if b.hello}
        {#if meta.monitor?.mode === 'replay'}<span class="chip {stateTone}" title="The machine's state in the recording" data-testid="monitor-state">{b.last?.state ?? 'no data yet'}</span>{/if}
        {#if b.hello.printer}<span class="pname" title="The printer of the stream">{b.hello.printer}</span>{/if}
      {:else}
        <span class="why">{b.conn.tone === 'muted' && view.link === 'open' ? 'Waiting for the host' : b.conn.detail}</span>
      {/if}
    </div>
    {#if b.last?.job}
      {@const j = b.last.job}
      <div class="job">
        <div class="jobline">
          <span class="file" title={j.name}>{j.name}</span>
          <span class="jstate">{j.state}{j.waiting ? ` · ${j.waiting}` : ''}</span>
        </div>
        <div class="progress" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round((j.progress ?? 0) * 100)} aria-label="Job progress">
          <span style:width="{(j.progress ?? 0) * 100}%"></span>
        </div>
        {#if pv === 'advanced'}
          <dl class="facts">
            <div><dt>Progress</dt><dd class="num">{pct(j.progress, 1)}</dd></div>
            <div><dt>Layer</dt><dd class="num">{j.layer ?? dash}</dd></div>
            <div><dt>Z</dt><dd class="num">{fmt(j.z_mm, 2, 'mm')}</dd></div>
            <div><dt>Elapsed</dt><dd class="num">{clock(j.elapsed_s)}</dd></div>
            <div><dt>Remaining</dt><dd class="num">{clock(j.remaining_s)}</dd></div>
            <div><dt>Line</dt><dd class="num">{j.line}{j.total_lines ? ` / ${j.total_lines}` : ''}</dd></div>
          </dl>
        {:else}
          <p class="jsum num">{pct(j.progress, 1)} · layer {j.layer ?? dash} · Z {fmt(j.z_mm, 2, 'mm')} · {clock(j.elapsed_s)} elapsed · {clock(j.remaining_s)} left</p>
        {/if}
      </div>
    {:else if b.hello}
      <div class="job idle">No print job in the stream.</div>
    {/if}
  </div>

</div>

<style>
  .ctl {
    gap: var(--s2);
  }
  .pname {
    font-weight: 600;
    color: var(--text);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .why {
    color: var(--text-2);
    font-size: var(--f-sm);
  }
  .jsum {
    margin: 0;
    font-size: var(--f-sm);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  @media (max-width: 899px) {
    .jsum {
      white-space: normal;
    }
  }
  .ctl :global(.status) {
    margin-bottom: 0;
  }
  .ctl :global(.toolbar) {
    margin-bottom: 0;
    padding: 0;
    border-bottom: 0;
  }
</style>
