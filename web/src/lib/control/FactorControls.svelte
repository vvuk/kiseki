<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- Speed and flow factors (`factors.set`, docs/proposals/explicit-actions-proposal.md
     sections 5 and 10). A slider sends on release only (`onchange`), never
     while dragging; the number shown is the `factors` object's, not the
     slider's position. While the user holds a slider (or a key-driven
     change is settling) the thumb ignores the object; a pointer release
     sends at once, key presses send once after the last one. -->
<script lang="ts">
  import { onDestroy } from 'svelte';
  import type { ControlView } from './view.svelte';
  import type { FactorsObj } from '../api/types';
  import { FACTOR_MAX, FACTOR_MIN, FACTOR_STEP } from './controls';

  let { view, enabled }: { view: ControlView; enabled: boolean } = $props();

  type Key = 'speed' | 'flow';
  const KEYS = [['speed', 'Speed'], ['flow', 'Flow']] as const;
  /** A run of arrow presses sends once, this long after the last. */
  const KEY_SETTLE_MS = 400;

  const factors = $derived(view.objs.get<FactorsObj>('factors'));
  // What the user dragged or typed to, while they hold the slider or the
  // request is not answered; the thumb follows the object only when unset.
  let local = $state<Partial<Record<Key, number>>>({});
  const pointer: Record<Key, boolean> = { speed: false, flow: false };
  const timer: Partial<Record<Key, ReturnType<typeof setTimeout>>> = {};
  const inflight: Record<Key, boolean> = { speed: false, flow: false };
  const again: Record<Key, boolean> = { speed: false, flow: false };

  const thumb = (key: Key) => local[key] ?? factors?.[key] ?? 100;
  const outside = (key: Key) => {
    const v = factors?.[key];
    return v !== undefined && (v < FACTOR_MIN || v > FACTOR_MAX);
  };

  function onInput(key: Key, e: Event) {
    local[key] = Number((e.currentTarget as HTMLInputElement).value);
  }

  function onChange(key: Key) {
    clearTimeout(timer[key]);
    if (pointer[key]) {
      pointer[key] = false;
      void send(key);
    } else {
      timer[key] = setTimeout(() => void send(key), KEY_SETTLE_MS);
    }
  }

  // One request at a time per slider; a change made meanwhile is sent when
  // the answer arrives. The input stays enabled, so the keyboard keeps focus.
  async function send(key: Key) {
    timer[key] = undefined;
    if (inflight[key]) {
      again[key] = true;
      return;
    }
    inflight[key] = true;
    try {
      do {
        again[key] = false;
        const v = local[key];
        if (v === undefined) break;
        const r = await view.setFactors({ [key]: v });
        // Refused: back to the value in force (the thumb follows the object).
        if (r === null && !again[key]) local[key] = undefined;
      } while (again[key]);
    } finally {
      inflight[key] = false;
    }
    if (timer[key] === undefined && !pointer[key]) local[key] = undefined;
  }

  function onBlur(key: Key) {
    // Let go without a change (back at the start value): follow the object.
    if (timer[key] === undefined && !inflight[key]) local[key] = undefined;
  }

  onDestroy(() => {
    for (const k of ['speed', 'flow'] as const) clearTimeout(timer[k]);
  });
</script>

<div class="row factors">
  {#each KEYS as [key, label] (key)}
    <label class:outside={outside(key)}>
      {label}
      <input
        type="range"
        min={FACTOR_MIN}
        max={FACTOR_MAX}
        step={FACTOR_STEP}
        value={thumb(key)}
        oninput={(e) => onInput(key, e)}
        onchange={() => onChange(key)}
        onpointerdown={() => (pointer[key] = true)}
        onkeydown={() => (pointer[key] = false)}
        onblur={() => onBlur(key)}
        aria-label={`${key} factor, %`}
        aria-valuetext={outside(key) ? `${factors?.[key]} %, outside the slider's range` : `${thumb(key)} %`}
        data-testid={`${key}-slider`}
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
  .outside input {
    outline: 1px dashed currentColor;
  }
  .hint {
    font-size: 0.85em;
    opacity: 0.75;
  }
</style>
