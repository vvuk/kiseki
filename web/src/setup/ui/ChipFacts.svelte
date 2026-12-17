<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- What follows from a board's chip, read-only: the firmware build
     target, the profile, the bridge and USB+CAN limits, and from the last
     check of the draft its flash, bootloader and links; what Kiseki's pin
     tables know of the chip and what they do not. -->
<script lang="ts">
  import { chipFacts } from '../boardpins';
  import type { BoardSummary, ChipInfo, ChipPins } from '../types';

  let { chip, info, pins, summary }: { chip: string; info: ChipInfo | null; pins: ChipPins | null; summary: BoardSummary | null } = $props();

  const facts = $derived(chipFacts(chip, info, pins, summary));
</script>

<section class="facts" aria-label="What follows from the chip" data-testid="chip-facts">
  <h4 class="small muted">What follows from {chip || 'the chip'}{#if !summary}<span class="dim later">(flash, bootloader and links once the board loads)</span>{/if}</h4>
  <dl>
    {#each facts as f (f.label)}
      <dt>{f.label}</dt>
      <dd>{f.text}</dd>
    {/each}
  </dl>
</section>

<style>
  .facts {
    border: 1px solid var(--border);
    border-radius: var(--r);
    padding: 8px 12px;
    margin-bottom: var(--s3);
    background: var(--surface-2, var(--surface));
  }
  h4 {
    margin: 0 0 6px;
    font-weight: 600;
  }
  .later {
    margin-left: 0.4em;
  }
  dl {
    display: grid;
    grid-template-columns: 140px minmax(0, 1fr);
    gap: 3px 12px;
    margin: 0;
    font-size: var(--f-sm);
  }
  dt {
    color: var(--text-3);
  }
  dd {
    margin: 0;
    overflow-wrap: anywhere;
  }
  @media (max-width: 560px) {
    dl {
      grid-template-columns: 1fr;
    }
    dd {
      margin-bottom: 4px;
    }
  }
</style>
