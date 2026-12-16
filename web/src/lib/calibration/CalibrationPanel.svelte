<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The guided calibration page as one panel (the Calibrate tab,
  // `#/calibration`): one section per procedure (`procedures.ts`): the
  // eddy probe and the resonance measurement; heater and pressure-advance
  // calibration are meant to join. Each section keeps its own steps,
  // requests and stop buttons. `#/calibration?section=resonance` opens
  // that section (the Input shaper panel's link).
  import { onMount } from 'svelte';
  import type { PanelProps } from '../panels/types';
  import { procedures } from './procedures';

  // The sections own their connection parts; nothing of the frame's is read.
  // eslint-disable-next-line @typescript-eslint/no-unused-vars
  let { app: _app }: PanelProps = $props();
  // Two Calibration panels may be on a page (each runs its own view of the
  // same daemon-held procedure): ids are per panel.
  const uid = $props.id();

  /** The section named in the address, if any. */
  function fromHash(): string | null {
    const q = location.hash.split('?')[1];
    const id = q ? new URLSearchParams(q).get('section') : null;
    return id && procedures.some((p) => p.id === id) ? id : null;
  }
  let current = $state(fromHash() ?? procedures[0].id);
  onMount(() => {
    const f = () => {
      const id = fromHash();
      if (id) current = id;
    };
    addEventListener('hashchange', f);
    return () => removeEventListener('hashchange', f);
  });
  const proc = $derived(procedures.find((p) => p.id === current) ?? procedures[0]);
</script>

<div class="page" data-testid="calibration">
  <header>
    {#if procedures.length > 1}
      <div class="tabs" role="tablist" aria-label="Procedures">
        {#each procedures as p (p.id)}
          <button role="tab" aria-selected={p.id === current} onclick={() => (current = p.id)}>{p.label}</button>
        {/each}
      </div>
    {/if}
  </header>
  <section aria-labelledby={`${uid}-proc`}>
    <h2 id={`${uid}-proc`}>{proc.label}</h2>
    {#key proc.id}<proc.component />{/key}
  </section>
</div>

<style>
  .page {
    max-width: 960px;
    width: 100%;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s3) var(--s4);
    margin-bottom: var(--s3);
  }
  h2 {
    margin: 0 0 var(--s3);
    font-size: var(--f-lg);
    font-weight: 600;
  }
  .tabs {
    display: flex;
    gap: var(--s1);
  }
  .tabs button {
    font: inherit;
    border: 1px solid var(--border);
    background: transparent;
    border-radius: 6px;
    padding: var(--s1) var(--s3);
    color: var(--text-2);
    cursor: pointer;
  }
  /* Fingers: the section switch 44 px on a coarse pointer. */
  @media (pointer: coarse) {
    .tabs button {
      min-height: 44px;
    }
  }
  .tabs button[aria-selected='true'] {
    background: var(--accent-soft);
    border-color: color-mix(in srgb, var(--accent) 45%, var(--border));
    color: var(--accent-text);
    font-weight: 600;
  }
</style>
