<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Fans and outputs (docs/proposals/web-ui-proposal.md section 6). Every
  // fan: its duty; a slider when it is set by hand (`fan.set`, sent on
  // release, the touch lock applies); its config rule when one sets it
  // (no slider: the daemon refuses a hand setting); the heater it is
  // linked to; held on by its heater or the device while hot. LEDs read
  // only (the daemon has no `led.set`; a console SET_LED line sets one):
  // kind, brightness, each LED's colour. In the library only where the
  // printer has a fan or an LED.
  import { reasons, stateWhy, fanPercent } from '../../control/controls';
  import FanSlider from '../../control/FanSlider.svelte';
  import { dash } from '../../monitor/format';
  import Aside from '../Aside.svelte';
  import LockLine from './LockLine.svelte';
  import type { PanelProps } from '../types';
  import type { DaemonObj, FanObj, LedObj, Summary } from '../../api/types';

  let { app, objs }: PanelProps = $props();
  const uid = $props.id();
  const summary = $derived<Summary | null>(objs.get<DaemonObj>('daemon')?.summary ?? null);
  const why = $derived(reasons(stateWhy(app), summary).heat);
  const lockId = $derived(`${uid}-lock`);
  const fans = $derived(objs.members<FanObj>('fans'));
  const leds = $derived(objs.members<LedObj>('leds'));
  let held = $state<Record<string, number | undefined>>({});

  const rgb = (c: [number, number, number, number]) => {
    const k = (v: number) => Math.round(Math.min(1, Math.max(0, v ?? 0)) * 255);
    // White adds to every channel (shown, not mixed exactly).
    const w = Math.min(1, Math.max(0, c[3] ?? 0));
    return `rgb(${Math.min(255, k(c[0]) + w * 255)}, ${Math.min(255, k(c[1]) + w * 255)}, ${Math.min(255, k(c[2]) + w * 255)})`;
  };
</script>

<Aside><span>{fans.length} {fans.length === 1 ? 'fan' : 'fans'}{leds.length ? ` · ${leds.length} ${leds.length === 1 ? 'LED output' : 'LED outputs'}` : ''}</span></Aside>

<div class="pp fans">
  <LockLine reason={why} id={lockId} testid="fans-lock" />
  {#if !fans.length && !leds.length}<p class="hint">No fans or LEDs (yet).</p>{/if}
  {#each fans as { name, value: f } (name)}
    {@const pctNow = held[name] ?? fanPercent(f.duty)}
    <div class="fan" data-testid={`fan-${name}`}>
      <div class="row">
        <span class="nm">{name}</span>
        {#if f.rule}<span class="pp-chip" style:--c="var(--accent)" title="Set by its config rule; not by hand" data-testid={`fan-${name}-rule`}>rule: {f.rule}</span>{/if}
        {#if f.heater}<span class="hint" title="The heater its config links it to">· {f.heater}</span>{/if}
        <span class="grow"></span>
        <span class="m val" class:held={held[name] !== undefined}>{f.duty == null ? dash : `${pctNow}%`}</span>
      </div>
      {#if f.rule}
        <div class="bar" aria-hidden="true"><span style:width={`${fanPercent(f.duty)}%`}></span></div>
      {:else}
        <FanSlider {app} {name} fan={f} enabled={why === null} describedby={why ? lockId : undefined} onhold={(v) => (held = { ...held, [name]: v })} />
      {/if}
      {#if f.forced}<p class="hint warn" data-testid={`fan-${name}-forced`}>Held on by {f.heater ? `heater ${f.heater}` : 'the device'} while hot (set: {fanPercent(f.set_duty)}%).</p>{/if}
    </div>
  {/each}

  {#if leds.length}
    <div class="sect">
      <span class="lbl">LEDs · shown only (a SET_LED line sets them)</span>
      {#each leds as { name, value: l } (name)}
        <div class="led row" data-testid={`led-${name}`}>
          <span class="nm">{name}</span>
          <span class="hint">{l.kind}</span>
          <span class="grow"></span>
          {#if l.colors?.length}
            <span class="sws">
              {#each l.colors.slice(0, 24) as c, i (i)}<i class="swc" style:background={rgb(c)} title={`LED ${i + 1}: r ${c[0].toFixed(2)} g ${c[1].toFixed(2)} b ${c[2].toFixed(2)} w ${c[3].toFixed(2)}`}></i>{/each}
              {#if l.colors.length > 24}<span class="hint">+{l.colors.length - 24}</span>{/if}
            </span>
          {:else if l.brightness != null}
            <span class="bright"><i style:opacity={0.15 + 0.85 * Math.min(1, Math.max(0, l.brightness))}></i><span class="m">{Math.round(l.brightness * 100)}%</span></span>
          {:else}
            <span class="m hint">{dash}</span>
          {/if}
        </div>
      {/each}
    </div>
  {/if}
</div>

<style>
  .fans {
    gap: var(--s3);
    overflow-y: auto;
  }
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
  .sws {
    display: inline-flex;
    flex-wrap: wrap;
    gap: 3px;
    justify-content: flex-end;
  }
  .swc {
    width: 12px;
    height: 12px;
    border-radius: 3px;
    border: 1px solid var(--border);
  }
  .bright {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .bright i {
    width: 12px;
    height: 12px;
    border-radius: 50%;
    background: #ffd36b;
    box-shadow: 0 0 6px #ffd36b;
  }
</style>
