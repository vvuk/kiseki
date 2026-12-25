<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // Links and clocks: throughput, clock round trip and uncertainty per
  // device; the table of message rates, drift, RTT, drops, state.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app, view: pv }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import TimeChart, { type SeriesSpec } from '../TimeChart.svelte';
  import { fmt, si } from '../format';
  import { col } from '../store';
  import { devColor, theme } from '../../theme.svelte';

  const linkSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return b.shown.flatMap(({ d, i }) => [
      { id: col.dev(i, 'tx'), label: `${d.name} tx`, color: devColor(i), k: 1e-3 },
      { id: col.dev(i, 'rx'), label: `${d.name} rx`, color: devColor(i), k: 1e-3, dash: [4, 3] },
    ]);
  });
  const rttSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return b.shown.map(({ d, i }) => ({ id: col.dev(i, 'rttm'), label: d.name, color: devColor(i) }));
  });
  const uncSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return b.shown.map(({ d, i }) => ({ id: col.dev(i, 'uncm'), label: d.name, color: devColor(i) }));
  });
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b}>
    {#key view.epoch}
      <div class="charts three">
        <TimeChart {view} label="Link throughput (solid: to the device; dashed: from it; 1 s mean)" series={linkSeries} unit="kB/s" digits={1} />
        <TimeChart {view} label="Clock exchange round trip (1 s mean)" series={rttSeries} unit="µs" />
        <TimeChart {view} label="Clock uncertainty (1 s mean)" series={uncSeries} unit="µs" digits={1} />
      </div>
    {/key}
    <table class="links">
      <!-- Fixed widths: a number that gains a digit moves nothing. Device
           and State share the rest. -->
      <colgroup>
        <col /><col style:width="3.5rem" /><col style:width="6rem" /><col style:width="6rem" /><col style:width="7.5rem" /><col style:width="9rem" /><col style:width="4.5rem" /><col />
      </colgroup>
      <thead>
        <tr><th>Device</th><th>Link</th><th class="num">Tx msg/s</th><th class="num">Rx msg/s</th><th class="num">Drift</th><th class="num">RTT (min)</th><th class="num">Drops</th><th>State</th></tr>
      </thead>
      <tbody>
        {#each b.shown as { d, i } (i)}
          {@const s = b.last?.devices[i]}
          {@const drops = s ? s.link.prio_failed + s.link.alive_dropped + s.link.stop_dropped + s.link.inbox_dropped : 0}
          <tr>
            <td data-l="Device" title={d.name}><span class="sw" style:--c={`var(--dev-${i % 6})`} aria-hidden="true"></span>{d.name}</td>
            <td data-l="Link">{d.link}</td>
            <td data-l="Tx msg/s" class="num">{si(b.latest(col.dev(i, 'txmps')))}</td>
            <td data-l="Rx msg/s" class="num">{si(b.latest(col.dev(i, 'rxmps')))}</td>
            <td data-l="Drift" class="num">{fmt(s?.clock.ppm, 2, 'ppm')}</td>
            <td data-l="RTT (min)" class="num">{fmt(s?.clock.rtt_us, 0)} ({fmt(s?.clock.min_rtt_us, 0)}) µs</td>
            <td data-l="Drops" class="num" class:warnText={drops > 0} title="stop/keepalive write failures, keepalives and stops dropped, unread datagrams">{drops}</td>
            <td data-l="State" class="state" class:faultText={!!s?.link.failed}>{s?.link.failed ?? 'ok'}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    {#if pv === 'advanced'}
      <p class="foot num">Stop relay: {b.last?.relay.stops ?? 0} stops, {b.last?.relay.alive_forwarded ?? 0} keepalives forwarded.</p>
    {/if}
  </Gate>
</div>
