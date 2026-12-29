<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<!-- The duty control of one fan (Fans and outputs, Temperatures): a
     fan set by its config rule (`with-motors`, `cool`) shows the rule and has no slider;
     any other fan gets a ReleaseSlider (0..100 % in steps of 5) sending
     `fan.set` on release only. The thumb shows the fan's duty (while
     `forced`, the held duty). -->
<script lang="ts">
  import type { App } from '../shell/app.svelte';
  import { Actions } from './actions';
  import type { FanObj } from '../api/types';
  import { fanPercent } from './controls';
  import ReleaseSlider from './ReleaseSlider.svelte';

  let {
    app,
    name,
    fan,
    enabled,
    describedby,
    onhold,
  }: { app: App; name: string; fan: FanObj; enabled: boolean; describedby?: string; onhold?: (v: number | undefined) => void } = $props();
  const act = $derived(new Actions(app));
</script>

{#if fan.rule}
  <span class="muted" title="Set by its config rule, not by hand" data-testid={`fan-${name}-rule`}>{fan.rule}</span>
{:else}
  <ReleaseSlider
    value={fanPercent(fan.duty)}
    min={0}
    max={100}
    step={5}
    send={(v) => act.setFan(name, v / 100)}
    label={`fan ${name} duty, %`}
    valuetext={(t) => `${t} %`}
    testid={`fan-${name}-slider`}
    disabled={!enabled}
    {describedby}
    {onhold}
  />
{/if}

<style>
  .muted {
    color: var(--text-3);
    font-size: var(--f-sm);
    margin: 0;
  }
</style>
