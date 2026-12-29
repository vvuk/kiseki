<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- One fan (Fans and outputs; Temperatures' advanced view): its duty; a
     slider when it is set by hand, its config rule and a bar when one
     sets it; the heater it is linked to; held on while hot. `why`: the
     reason it cannot be set now, shown by the caller at `lockId`. -->
<script lang="ts">
  import type { App } from '../../shell/app.svelte';
  import type { FanObj } from '../../api/types';
  import { fanPercent } from '../../control/controls';
  import FanSlider from '../../control/FanSlider.svelte';
  import { dash } from '../../monitor/format';

  let { app, name, fan: f, why, lockId }: { app: App; name: string; fan: FanObj; why: string | null; lockId: string } = $props();
  /** The dragged value while the slider is held. */
  let held = $state<number | undefined>();
  const pctNow = $derived(held ?? fanPercent(f.duty));
</script>

<div class="fan" data-testid={`fan-${name}`}>
  <div class="row">
    <span class="nm">{name}</span>
    {#if f.rule}<span class="pp-chip" style:--c="var(--accent)" title="Set by its config rule; not by hand" data-testid={`fan-${name}-rule`}>rule: {f.rule}</span>{/if}
    {#if f.heater}<span class="hint" title="The heater its config links it to">· {f.heater}</span>{/if}
    <span class="grow"></span>
    <span class="m val" class:held={held !== undefined}>{f.duty == null ? dash : `${pctNow}%`}</span>
  </div>
  {#if f.rule}
    <div class="bar" aria-hidden="true"><span style:width={`${fanPercent(f.duty)}%`}></span></div>
  {:else}
    <FanSlider {app} {name} fan={f} enabled={why === null} describedby={why ? lockId : undefined} onhold={(v) => (held = v)} />
  {/if}
  {#if f.forced}<p class="hint warn" data-testid={`fan-${name}-forced`}>Held on by {f.heater ? `heater ${f.heater}` : 'the device'} while hot (set: {fanPercent(f.set_duty)}%).</p>{/if}
</div>

<style>
  .fan {
    display: flex;
    flex-direction: column;
    gap: 6px;
  }
  .nm {
    font-size: 14px;
    font-weight: 500;
  }
  .val {
    font-size: 15px;
  }
  .val.held {
    color: var(--accent-text);
  }
  .bar {
    height: 6px;
    border-radius: 999px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .bar span {
    display: block;
    height: 100%;
    background: var(--accent);
    opacity: 0.6;
  }
</style>
