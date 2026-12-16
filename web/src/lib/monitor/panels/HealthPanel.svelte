<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  // The few numbers that answer "is this print healthy?": per device the
  // motion queued now and its least over 10 s against the guarantee, the
  // speed, each heater, each device's link; a 60 s sparkline each.
  import { untrack } from 'svelte';
  import type { PanelProps } from '../../panels/types';
  import { Bits, useMonitor } from './bits.svelte';
  import Gate from './Gate.svelte';
  let { app }: PanelProps = $props();
  const { view, tab } = untrack(() => useMonitor(app));
  const b = new Bits(view);
  import Spark from '../Spark.svelte';
  import { fmt, ms, pct } from '../format';
  import { col } from '../store';
  import { devColor, serColor } from '../../theme.svelte';
</script>

<div class="mon" data-monitor-tab={tab}>
  <Gate {view} bits={b} compact>
    {@const hello = b.hello!}
    <section class="strip" aria-label="Health at a glance">
      {#each b.shown as { d, i } (i)}
        {@const now = b.last?.devices[i]?.queued_s}
        {@const least = b.recentLeast(i)}
        {@const tone = b.queueTone(least ?? now)}
        <div class="tile {tone}" title="Motion queued on {d.name}: now, and the least over the last 10 s (guarantee {ms(hello.min_queue_time_s)})" data-testid="health-tile">
          <div class="tl"><span class="sw" style:--c={`var(--dev-${i % 6})`} aria-hidden="true"></span>{d.name} queued</div>
          <div class="tv num">{now == null ? 'idle' : ms(now)}</div>
          <div class="ts num">least 10 s <b>{ms(least)}</b></div>
          <Spark {view} id={col.dev(i, 'qmin')} k={1e3} ref={hello.min_queue_time_s * 1e3} color={b.toneColor(tone === 'muted' ? 'ok' : tone)} />
        </div>
      {/each}
      <div class="tile muted" data-testid="health-tile">
        <div class="tl">Speed</div>
        <div class="tv num">{fmt(b.last?.motion.speed_mm_s, 0, 'mm/s')}</div>
        <div class="ts num">ahead <b>{fmt(b.last?.motion.ahead_s, 2, 's')}</b></div>
        <Spark {view} id={col.speed} color={b.c.text2} />
      </div>
      {#each hello.heaters as h, k (h)}
        {@const s = b.last?.heaters[k]}
        {@const off = !s || s.target_c <= 0}
        {@const err = s?.temp_c == null ? null : s.temp_c - s.target_c}
        {@const tone = s?.temp_c == null ? 'muted' : off ? 'muted' : Math.abs(err ?? 0) > 10 ? 'warn' : 'ok'}
        <div class="tile {tone}" data-testid="health-tile">
          <div class="tl">{h}</div>
          <div class="tv num">{fmt(s?.temp_c, 1, '°C')}</div>
          <div class="ts num">{off ? 'off' : `target ${fmt(s?.target_c, 0, '°C')} · ${pct(s?.duty)}`}</div>
          <Spark {view} id={col.heater(k, 'temp')} color={serColor(k + 1)} />
        </div>
      {/each}
      {#each b.shown as { d, i } (i)}
        {@const s = b.last?.devices[i]}
        {@const drops = s ? s.link.prio_failed + s.link.alive_dropped + s.link.stop_dropped + s.link.inbox_dropped : 0}
        {@const tone = s?.link.failed ? 'fault' : drops > 0 ? 'warn' : s ? 'ok' : 'muted'}
        <div class="tile {tone}" title="{d.name} over {d.link}: {s?.link.failed ?? 'link ok'}; {drops} drops" data-testid="health-tile">
          <div class="tl">{d.name} link</div>
          <div class="tv num">{s?.link.failed ? 'failed' : `${fmt(s?.clock.rtt_us, 0)} µs`}</div>
          <div class="ts num">{d.link} · drops <b>{drops}</b></div>
          <Spark {view} id={col.dev(i, 'rttm')} color={devColor(i)} />
        </div>
      {/each}
    </section>
  </Gate>
</div>

<style>
  .strip {
    margin-bottom: 0 !important;
  }
</style>
