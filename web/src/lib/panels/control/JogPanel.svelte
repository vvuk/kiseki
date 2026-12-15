<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Jog: relative moves in machine coordinates, one at a time, and the
  // extruder. Ported from the control page as it was.
  import { E_STEPS, JOG_STEPS, enabled } from '../../control/controls';
  import { Actions } from '../../control/actions';
  import Aside from '../Aside.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, Summary, ToolheadObj } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  const act = $derived(new Actions(app));
  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const open = $derived(app.link === 'open' && !app.problem);
  const en = $derived(enabled(open ? summary : null));
  const homedAxes = $derived(objs.get<ToolheadObj>('toolhead')?.homed ?? { x: false, y: false, z: false });
  // One jog at a time: fast clicks would queue jogs that keep running
  // after the user stops.
  const jogging = $derived(app.isBusy('machine.jog'));
  let step = $state<number>(10);
  let eStep = $state<number>(5);
  // Radio group names unique per panel (a tab may hold two Jog panels).
  const uid = Math.random().toString(36).slice(2, 8);
</script>

<Aside><span title="Relative moves in machine coordinates (no G-code offset); homed axes, inside the limits">machine coordinates</span></Aside>

<div class="cp">
  <div class="row" role="radiogroup" aria-label="Jog step">
    Step
    {#each JOG_STEPS as s (s)}
      <label class="pick"><input type="radio" name={`step-${uid}`} value={s} bind:group={step} /> {s} mm</label>
    {/each}
  </div>
  <div class="jog">
    <div class="pad">
      <button style:grid-area="yp" disabled={!en.move || jogging || !homedAxes.y} onclick={() => act.jog('y', step)}>Y+</button>
      <button style:grid-area="xm" disabled={!en.move || jogging || !homedAxes.x} onclick={() => act.jog('x', -step)}>X−</button>
      <button style:grid-area="xp" disabled={!en.move || jogging || !homedAxes.x} onclick={() => act.jog('x', step)}>X+</button>
      <button style:grid-area="ym" disabled={!en.move || jogging || !homedAxes.y} onclick={() => act.jog('y', -step)}>Y−</button>
    </div>
    <div class="col">
      <button disabled={!en.move || jogging || !homedAxes.z} onclick={() => act.jog('z', step)}>Z+</button>
      <button disabled={!en.move || jogging || !homedAxes.z} onclick={() => act.jog('z', -step)}>Z−</button>
    </div>
    <div class="col">
      <div class="row" role="radiogroup" aria-label="Extruder step">
        {#each E_STEPS as s (s)}
          <label class="pick"><input type="radio" name={`estep-${uid}`} value={s} bind:group={eStep} /> {s}</label>
        {/each}
      </div>
      <button disabled={!en.move || jogging} title="Only when the hotend is hot enough" onclick={() => act.jog('e', eStep)}>Extrude {eStep} mm</button>
      <button disabled={!en.move || jogging} onclick={() => act.jog('e', -eStep)}>Retract {eStep} mm</button>
    </div>
  </div>
</div>
