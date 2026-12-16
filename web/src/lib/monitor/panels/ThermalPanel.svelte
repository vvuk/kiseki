<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Thermal: temperature with the target dashed, heater duty, the fans.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import TimeChart, { type SeriesSpec } from '../TimeChart.svelte';
  import { pct } from '../format';
  import { col } from '../store';
  import { fanRunning, fanSet } from '../../telemetry/fan';
  import { serColor, theme } from '../../theme.svelte';

  const tempSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return (b.hello?.heaters ?? []).flatMap((h, k) => [
      { id: col.heater(k, 'temp'), label: h, color: serColor(k + 1), width: 1.75 },
      { id: col.heater(k, 'target'), label: `${h} target`, color: serColor(k + 1), dash: [4, 3], width: 1 },
    ]);
  });
  const dutySeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return (b.hello?.heaters ?? []).map((h, k) => ({ id: col.heater(k, 'duty'), label: h, color: serColor(k + 1), k: 100 }));
  });
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    {@const hello = b.hello!}
    {#key view.epoch}
      <div class="charts three">
        <TimeChart {view} label="Temperature (dashed: target)" series={tempSeries} unit="°C" />
        <TimeChart {view} label="Heater duty" series={dutySeries} unit="%" yMax={100} />
        {#if hello.fans.length}
          <div>
            <div class="caption">Fans</div>
            <ul class="fans">
              {#each hello.fans as f, k (f)}
                {@const s = b.last?.fans[k]}
                <li>
                  <span class="fname">{f}</span>
                  <span class="track"><span class="fill" style:width="{fanRunning(s) * 100}%"></span></span>
                  <span class="num v" title={s?.forced ? `${hello.fan_heaters?.[k] ? `held on by heater ${hello.fan_heaters[k]}` : 'held on by the device'} while hot; set: ${pct(fanSet(s))}` : ''}>{s ? pct(fanRunning(s)) : pct(undefined)}{#if s?.forced}<span class="held">{hello.fan_heaters?.[k] ?? 'held'}</span>{/if}</span>
                </li>
              {/each}
            </ul>
          </div>
        {/if}
      </div>
    {/key}
  </Gate>
</div>
