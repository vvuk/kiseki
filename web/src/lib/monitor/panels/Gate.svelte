<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // What a monitor panel shows before it has a stream, said inside the
  // panel (never a blank chart): the feed refused (telemetry off, busy or
  // failed, not logged in, no answer), still connecting, or open and
  // waiting for the host's first snapshot; a stream whose format this
  // page does not know. Once a stream is there the panel's content shows,
  // with a line over it while the feed is lost (the charts keep what
  // arrived).
  import type { Snippet } from 'svelte';
  import type { MonitorView } from '../view.svelte';
  import type { Bits } from './bits.svelte';
  import ViewChip from './ViewChip.svelte';

  let { view, bits, compact = false, children }: { view: MonitorView; bits: Bits; compact?: boolean; children: Snippet } = $props();

  const problem = $derived.by(() => {
    void view.tick;
    void view.link;
    return view.store.problem;
  });
  const status = $derived.by(() => {
    void view.tick;
    return view.store.monitor?.status ?? null;
  });
  /** Why the feed is not there, with a heading. */
  const why = $derived.by((): { title: string; text: string; kind: string } | null => {
    if (view.link === 'open') return null;
    const a = view.away;
    if (!a) return { title: 'Connecting to the monitor', text: 'Opening the telemetry feed of the server that served this page.', kind: 'connecting' };
    if (a.status === 404) return { title: 'Telemetry off', text: `${a.message} Start it without --no-telemetry to see this panel.`, kind: 'off' };
    if (a.status === 401) return { title: 'Not logged in', text: a.message, kind: 'login' };
    if (a.status === 503) return { title: 'Monitor not available', text: `${a.message} Retrying.`, kind: 'busy' };
    if (a.status === 0) return { title: 'No answer', text: `${a.message} Retrying.`, kind: 'gone' };
    return { title: 'Monitor not available', text: `${a.message} Retrying.`, kind: 'other' };
  });
</script>

{#if problem}
  <div class="gate fault" role="alert" data-testid="monitor-gate" data-kind="format">
    <b>This stream cannot be shown</b>
    <span>{problem}</span>
  </div>
{:else if !bits.hello}
  <div class="gate" class:compact role="status" data-testid="monitor-gate" data-kind={why?.kind ?? 'waiting'}>
    {#if why}
      <b>{why.title}</b>
      <span>{why.text}</span>
    {:else}
      <b>Waiting for the host</b>
      <span>{status ? `The monitor reports: ${status}.` : 'The monitor has no telemetry stream yet.'} The stream starts when the daemon's printer is connected; this fills in by itself.</span>
    {/if}
  </div>
{:else}
  {#if why}
    <p class="lost" role="status" data-testid="monitor-lost">{why.title}: {why.text} Showing what arrived.</p>
  {/if}
  <ViewChip {view} {bits} />
  {@render children()}
{/if}

<style>
  .gate {
    flex: 1 1 auto;
    display: flex;
    flex-direction: column;
    justify-content: center;
    align-items: center;
    gap: var(--s1);
    text-align: center;
    color: var(--text-2);
    font-size: var(--f-sm);
    padding: var(--s3);
    min-height: 0;
    border: 1px dashed var(--border);
    border-radius: var(--r);
    background: color-mix(in srgb, var(--surface-2) 50%, transparent);
  }
  .gate.compact {
    padding: var(--s2);
  }
  .gate b {
    color: var(--text);
    font-weight: 600;
  }
  .gate span {
    max-width: 34rem;
  }
  .gate[data-kind='off'] b,
  .gate[data-kind='busy'] b,
  .gate[data-kind='gone'] b {
    color: var(--warn);
  }
  .gate.fault b {
    color: var(--fault);
  }
  .lost {
    margin: 0;
    flex: none;
    font-size: var(--f-xs);
    color: var(--warn);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
</style>
