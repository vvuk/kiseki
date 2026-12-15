<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Speed and flow factors (`factors.set`, docs/proposals/explicit-actions-proposal.md
     sections 5 and 10). Each slider is a ReleaseSlider: sent on release
     only, never while dragging; the number shown is the `factors` object's,
     not the slider's position. -->
<script lang="ts">
  import type { App } from '../shell/app.svelte';
  import type { Objects } from '../api/objects';
  import { Actions } from './actions';
  import type { FactorsObj } from '../api/types';
  import { FACTOR_MAX, FACTOR_MIN, FACTOR_STEP } from './controls';
  import ReleaseSlider from './ReleaseSlider.svelte';

  // `objs`: the panel's own objects (`factors` complete or absent).
  let { app, objs, enabled }: { app: App; objs: Objects; enabled: boolean } = $props();
  const act = $derived(new Actions(app));

  type Key = 'speed' | 'flow';
  const KEYS = [['speed', 'Speed'], ['flow', 'Flow']] as const;

  const factors = $derived(objs.get<FactorsObj>('factors'));
  const outside = (key: Key) => {
    const v = factors?.[key];
    return v !== undefined && (v < FACTOR_MIN || v > FACTOR_MAX);
  };
</script>

<div class="row factors">
  {#each KEYS as [key, label] (key)}
    <label class:outside={outside(key)}>
      {label}
      <ReleaseSlider
        value={factors ? factors[key] : 100}
        min={FACTOR_MIN}
        max={FACTOR_MAX}
        step={FACTOR_STEP}
        send={(v) => act.setFactors({ [key]: v })}
        label={`${key} factor, %`}
        valuetext={(t) => (outside(key) ? `${factors?.[key]} %, outside the slider's range` : `${t} %`)}
        testid={`${key}-slider`}
        disabled={!enabled || !factors}
      />
      <span class="num" data-testid={`${key}-value`}>{factors ? `${factors[key]} %` : '–'}</span>
      {#if outside(key)}
        <span class="hint" data-testid={`${key}-outside`}>outside {FACTOR_MIN}..{FACTOR_MAX}, set by a line</span>
      {/if}
    </label>
  {/each}
  <span class="hint">Applies from the next planned move, also while printing; 100 % at every job's start and end. Sent when you let go of the slider.</span>
</div>

<style>
  .outside :global(input) {
    outline: 1px dashed currentColor;
  }
  .hint {
    font-size: 0.85em;
    opacity: 0.75;
  }
</style>
