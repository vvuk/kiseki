<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The calibration page (`#/calibration`): one section per procedure
  // (src/lib/calibration/procedures.ts): the eddy probe and the resonance
  // measurement; heater and pressure-advance calibration are meant to join.
  import { procedures } from '../lib/calibration/procedures';

  let current = $state(procedures[0].id);
  const proc = $derived(procedures.find((p) => p.id === current) ?? procedures[0]);
</script>

<div class="page">
  <header>
    <h1>Calibration</h1>
    {#if procedures.length > 1}
      <div class="tabs" role="tablist" aria-label="Procedures">
        {#each procedures as p (p.id)}
          <button role="tab" aria-selected={p.id === current} onclick={() => (current = p.id)}>{p.label}</button>
        {/each}
      </div>
    {/if}
  </header>
  <section aria-labelledby="proc-title">
    <h2 id="proc-title">{proc.label}</h2>
    {#key proc.id}<proc.component />{/key}
  </section>
</div>

<style>
  .page {
    max-width: 960px;
  }
  header {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s3) var(--s4);
    margin-bottom: var(--s3);
  }
  h1 {
    margin: 0;
    font-size: var(--f-xl);
    font-weight: 650;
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
  .tabs button[aria-selected='true'] {
    background: var(--surface-2);
    color: var(--text);
  }
</style>
