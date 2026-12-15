<!--
  This Source Code Form is subject to the terms of the Mozilla Public
  License, v. 2.0. If a copy of the MPL was not distributed with this
  file, You can obtain one at https://mozilla.org/MPL/2.0/.
-->

<script lang="ts">
  import { onDestroy, onMount } from 'svelte';
  import HeatStrip from '../lib/monitor/HeatStrip.svelte';
  import Panel from '../lib/monitor/Panel.svelte';
  import Spark from '../lib/monitor/Spark.svelte';
  import TimeChart, { type SeriesSpec, type Threshold } from '../lib/monitor/TimeChart.svelte';
  import XYTrace from '../lib/monitor/XYTrace.svelte';
  import { clock, dash, fmt, ms, pct, si } from '../lib/monitor/format';
  import { col } from '../lib/monitor/store';
  import { fanRunning, fanSet } from '../lib/telemetry/fan';
  import { MonitorView, WINDOWS } from '../lib/monitor/view.svelte';
  import { cssVar, devColor, serColor, theme } from '../lib/theme.svelte';

  const view = new MonitorView();
  onMount(() => view.start());
  onDestroy(() => view.stop());

  // Static parts change only with a new stream (epoch); live parts with
  // tick. `view.snap` is the newest snapshot, frozen while paused.
  const hello = $derived.by(() => {
    void view.epoch;
    return view.store.hello;
  });
  const last = $derived.by(() => {
    void view.tick;
    return view.snap;
  });
  const meta = $derived.by(() => {
    void view.tick;
    void view.link;
    return {
      monitor: view.store.monitor,
      phase: view.store.phase,
      dropped: view.store.dropped,
      events: view.store.events.slice(-200).reverse(),
      problem: view.store.problem,
    };
  });
  const devs = $derived((hello?.devices ?? []).map((d, i) => ({ d, i })));
  const shown = $derived(devs.filter((x) => !view.hidden.includes(x.i)));
  // Colours are read from the theme: depend on its version.
  const c = $derived.by(() => {
    void theme.version;
    return { warn: cssVar('--warn'), fault: cssVar('--fault'), ok: cssVar('--ok'), text2: cssVar('--text-2'), text3: cssVar('--text-3') };
  });

  const conn = $derived.by((): { label: string; tone: 'ok' | 'warn' | 'fault' | 'muted'; detail: string } => {
    void view.tick;
    const m = meta.monitor;
    if (view.link === 'closed') return { label: 'closed', tone: 'muted', detail: 'The page closed the WebSocket' };
    if (view.link === 'connecting') return { label: 'connecting', tone: 'muted', detail: 'Opening the WebSocket to the monitor' };
    if (view.link === 'reconnecting')
      return { label: 'monitor away', tone: 'warn', detail: `The monitor is not reachable; retrying (attempt ${view.feed.attempt})` };
    if (m?.mode === 'replay') return { label: m.ended ? 'replay ended' : 'replay', tone: 'muted', detail: m.status };
    if (m && !m.status.startsWith('connected')) return { label: 'host away', tone: 'warn', detail: m.status };
    if (meta.phase === 'backlog') return { label: 'loading', tone: 'muted', detail: 'Receiving the backlog' };
    return { label: 'live', tone: 'ok', detail: m?.status ?? 'connected' };
  });

  const stateTone = $derived(
    !last ? 'muted' : /fault|shut/.test(last.state) ? 'fault' : /fail|cancel/.test(last.job?.state ?? '') ? 'warn' : 'ok',
  );

  type Tone = 'ok' | 'warn' | 'fault' | 'muted';
  const toneColor = (t: Tone) => (t === 'fault' ? c.fault : t === 'warn' ? c.warn : t === 'ok' ? c.ok : c.text3);

  /** Queue tone: below the guarantee is a fault, within 1.2x of it a warning. */
  function queueTone(q: number | null | undefined): Tone {
    if (q == null || !hello) return 'muted';
    const g = hello.min_queue_time_s;
    return q < g ? 'fault' : q < g * 1.2 ? 'warn' : 'ok';
  }
  /** The least queued time in the last 10 s of the shown range. */
  function recentLeast(i: number): number | null {
    void view.tick;
    const st = view.store;
    const q = st.cols.get(col.dev(i, 'qmin'));
    if (!q || !st.t.length) return null;
    const t1 = Math.min(view.range[1], st.t[st.t.length - 1]);
    let lo: number | null = null;
    for (let j = st.t.length - 1; j >= 0 && st.t[j] >= t1 - 10; j--) {
      if (st.t[j] > t1) continue;
      const v = q[j];
      if (v != null && (lo === null || v < lo)) lo = v;
    }
    return lo;
  }

  // Chart specs (rebuilt only when the stream, the device set or the theme changes).
  const queueSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return shown.flatMap(({ d, i }) => [
      { id: col.dev(i, 'qmin'), label: d.name, color: devColor(i), k: 1e3, width: 1.75 },
      { id: col.dev(i, 'runmin'), label: `${d.name} least`, color: devColor(i), k: 1e3, dash: [3, 3], width: 1, quiet: true },
    ]);
  });
  const guarantee = $derived<Threshold[]>(
    hello ? [{ value: hello.min_queue_time_s * 1e3, label: `guarantee ${ms(hello.min_queue_time_s)}`, color: c.warn }] : [],
  );
  const segSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return shown.map(({ d, i }) => ({ id: col.dev(i, 'segps'), label: d.name, color: devColor(i) }));
  });
  const segLimits = $derived<Threshold[]>(
    shown
      .filter(({ d }) => d.seg_rate_link_per_s != null)
      .map(({ d, i }) => ({ value: d.seg_rate_link_per_s!, label: `${d.name} link limit ${si(d.seg_rate_link_per_s)}/s`, color: devColor(i) })),
  );
  const stepSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    let n = 0;
    return shown.flatMap(({ d, i }) =>
      d.motors.map((m, j) => ({ id: col.motor(i, j, 'sps'), label: `${m.name}`, color: serColor(n++), k: 1e-3 })),
    );
  });
  const linkSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return shown.flatMap(({ d, i }) => [
      { id: col.dev(i, 'tx'), label: `${d.name} tx`, color: devColor(i), k: 1e-3 },
      { id: col.dev(i, 'rx'), label: `${d.name} rx`, color: devColor(i), k: 1e-3, dash: [4, 3] },
    ]);
  });
  const rttSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return shown.map(({ d, i }) => ({ id: col.dev(i, 'rttm'), label: d.name, color: devColor(i) }));
  });
  const uncSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return shown.map(({ d, i }) => ({ id: col.dev(i, 'uncm'), label: d.name, color: devColor(i) }));
  });
  const tempSeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return (hello?.heaters ?? []).flatMap((h, k) => [
      { id: col.heater(k, 'temp'), label: h, color: serColor(k + 1), width: 1.75 },
      { id: col.heater(k, 'target'), label: `${h} target`, color: serColor(k + 1), dash: [4, 3], width: 1 },
    ]);
  });
  const dutySeries = $derived.by((): SeriesSpec[] => {
    void theme.version;
    return (hello?.heaters ?? []).map((h, k) => ({ id: col.heater(k, 'duty'), label: h, color: serColor(k + 1), k: 100 }));
  });

  /** Latest of a store column (1 s rates). */
  function latest(id: string): number | null {
    void view.tick;
    const st = view.store;
    const cc = st.cols.get(id);
    if (!cc) return null;
    for (let j = cc.length - 1; j >= Math.max(0, cc.length - 40); j--) if (cc[j] != null) return cc[j];
    return null;
  }

  function onKey(e: KeyboardEvent): void {
    const t = e.target as HTMLElement | null;
    if (t && /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName)) return;
    // On a button, space and Enter press it; every other key still works.
    if (t?.tagName === 'BUTTON' && (e.key === ' ' || e.key === 'Enter')) return;
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === ' ' || e.key === 'p') {
      e.preventDefault();
      view.togglePause();
    } else if (e.key === 'Escape') view.resetZoom();
    else if (e.key === '-') view.zoomOut();
    else if (/^[1-4]$/.test(e.key)) view.setWindow(WINDOWS[+e.key - 1].s);
  }

  function zoomToEvent(t: number): void {
    void view.zoomTo(t - 15, t + 15);
  }
  const eventCol = (l: string) => (l === 'fault' ? 'fault' : l === 'warn' ? 'warn' : 'info');
</script>

<svelte:window onkeydown={onKey} />

{#if meta.problem}
  <div class="banner fault" role="alert">{meta.problem}</div>
{/if}
{#if view.away && view.link !== 'open'}
  <div class="banner warn" role="alert" data-testid="feed-away">{view.away.message} Retrying.</div>
{/if}

<header class="status">
  <div class="who">
    <h1>{hello?.printer || 'Kiseki monitor'}</h1>
    <span class="chip {stateTone}">{last?.state ?? 'no data yet'}</span>
    <span class="conn {conn.tone}" title={conn.detail} role="status">
      <span class="dot" aria-hidden="true"></span>{conn.label}
    </span>
  </div>
  {#if last?.job}
    {@const j = last.job}
    <div class="job">
      <div class="jobline">
        <span class="file" title={j.name}>{j.name}</span>
        <span class="jstate">{j.state}{j.waiting ? ` · ${j.waiting}` : ''}</span>
      </div>
      <div class="progress" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.round((j.progress ?? 0) * 100)} aria-label="Job progress">
        <span style:width="{(j.progress ?? 0) * 100}%"></span>
      </div>
      <dl class="facts">
        <div><dt>Progress</dt><dd class="num">{pct(j.progress, 1)}</dd></div>
        <div><dt>Layer</dt><dd class="num">{j.layer ?? dash}</dd></div>
        <div><dt>Z</dt><dd class="num">{fmt(j.z_mm, 2, 'mm')}</dd></div>
        <div><dt>Elapsed</dt><dd class="num">{clock(j.elapsed_s)}</dd></div>
        <div><dt>Remaining</dt><dd class="num">{clock(j.remaining_s)}</dd></div>
        <div><dt>Line</dt><dd class="num">{j.line}{j.total_lines ? ` / ${j.total_lines}` : ''}</dd></div>
      </dl>
    </div>
  {:else}
    <div class="job idle">{hello ? 'No print job: the printer is idle.' : ''}</div>
  {/if}
</header>

{#if !hello}
  <section class="waiting" aria-live="polite">
    {#if view.link !== 'open'}
      <h2>Waiting for the monitor</h2>
      <p>This page shows the telemetry feed of the server that served it (<code>ks-printer</code>); it is not reachable right now and the page retries on its own.</p>
    {:else}
      <h2>Waiting for the host</h2>
      <p>
        {meta.monitor?.status ? `The monitor reports: ${meta.monitor.status}.` : 'The monitor has no telemetry stream yet.'}
        The stream starts when the daemon's printer is connected; this page fills in by itself.
      </p>
    {/if}
  </section>
{:else}

<!-- The few numbers that answer "is this print healthy?". -->
<section class="strip" aria-label="Health at a glance">
  {#each shown as { d, i } (i)}
    {@const now = last?.devices[i]?.queued_s}
    {@const least = recentLeast(i)}
    {@const tone = queueTone(least ?? now)}
    <div class="tile {tone}" title="Motion queued on {d.name}: now, and the least over the last 10 s (guarantee {ms(hello.min_queue_time_s)})">
      <div class="tl"><span class="sw" style:--c={`var(--dev-${i % 6})`} aria-hidden="true"></span>{d.name} queued</div>
      <div class="tv num">{now == null ? 'idle' : ms(now)}</div>
      <div class="ts num">least 10 s <b>{ms(least)}</b></div>
      <Spark {view} id={col.dev(i, 'qmin')} k={1e3} ref={hello.min_queue_time_s * 1e3} color={toneColor(tone === 'muted' ? 'ok' : tone)} />
    </div>
  {/each}
  <div class="tile muted">
    <div class="tl">Speed</div>
    <div class="tv num">{fmt(last?.motion.speed_mm_s, 0, 'mm/s')}</div>
    <div class="ts num">ahead <b>{fmt(last?.motion.ahead_s, 2, 's')}</b></div>
    <Spark {view} id={col.speed} color={c.text2} />
  </div>
  {#each hello.heaters as h, k (h)}
    {@const s = last?.heaters[k]}
    {@const off = !s || s.target_c <= 0}
    {@const err = s?.temp_c == null ? null : s.temp_c - s.target_c}
    {@const tone = s?.temp_c == null ? 'muted' : off ? 'muted' : Math.abs(err ?? 0) > 10 ? 'warn' : 'ok'}
    <div class="tile {tone}">
      <div class="tl">{h}</div>
      <div class="tv num">{fmt(s?.temp_c, 1, '°C')}</div>
      <div class="ts num">{off ? 'off' : `target ${fmt(s?.target_c, 0, '°C')} · ${pct(s?.duty)}`}</div>
      <Spark {view} id={col.heater(k, 'temp')} color={serColor(k + 1)} />
    </div>
  {/each}
  {#each shown as { d, i } (i)}
    {@const s = last?.devices[i]}
    {@const drops = s ? s.link.prio_failed + s.link.alive_dropped + s.link.stop_dropped + s.link.inbox_dropped : 0}
    {@const tone = s?.link.failed ? 'fault' : drops > 0 ? 'warn' : s ? 'ok' : 'muted'}
    <div class="tile {tone}" title="{d.name} over {d.link}: {s?.link.failed ?? 'link ok'}; {drops} drops">
      <div class="tl">{d.name} link</div>
      <div class="tv num">{s?.link.failed ? 'failed' : `${fmt(s?.clock.rtt_us, 0)} µs`}</div>
      <div class="ts num">{d.link} · drops <b>{drops}</b></div>
      <Spark {view} id={col.dev(i, 'rttm')} color={devColor(i)} />
    </div>
  {/each}
</section>

<div class="toolbar" role="toolbar" aria-label="Display">
  <div class="seg" role="group" aria-label="Time window">
    {#each WINDOWS as w, n (w.label)}
      <button aria-pressed={!view.zoom && view.windowS === w.s} onclick={() => view.setWindow(w.s)} title="Window {w.label} (key {n + 1})">{w.label}</button>
    {/each}
  </div>
  <button class="btn" aria-pressed={view.paused} onclick={() => view.togglePause()} title="Freeze the page; data keeps arriving (space)">
    {view.paused ? 'Resume' : 'Pause'}
  </button>
  <button class="btn" onclick={() => view.zoomOut()} title="Zoom out (key -)">Zoom out</button>
  {#if view.zoom}
    <button class="btn" onclick={() => view.resetZoom()} title="Back to the live window (Esc)">Reset zoom</button>
  {/if}
  <div class="devs" role="group" aria-label="Devices shown">
    {#each devs as { d, i } (i)}
      <button class="dev" aria-pressed={!view.hidden.includes(i)} onclick={() => view.toggleDevice(i)} style:--c={`var(--dev-${i % 6})`} title="{d.board} over {d.link}">
        <span class="sw" aria-hidden="true"></span>{d.name}
      </button>
    {/each}
  </div>
  <span class="hint">
    {#if view.paused}<b class="paused">Paused</b> · data keeps arriving ·{/if}
    {#if view.loading}Loading history…{:else if view.note}{view.note}{:else if view.zoom}Zoomed {clock(view.zoom[0])} – {clock(view.zoom[1])}{:else}Drag across a chart to zoom{/if}
    {#if meta.monitor?.dropped}<span class="dropped num" title="Gaps in the tap's sequence as the monitor received it"> · {meta.monitor.dropped} snapshots missing (tap)</span>{/if}
    {#if meta.dropped}<span class="dropped num" title="Live snapshots that did not reach this page"> · {meta.dropped} lost on the way to this page</span>{/if}
  </span>
</div>

{#key view.epoch}
<div class="grid">
  <Panel title="Queue health" span={8}>
    {#snippet aside()}
      <span class="stats">
        {#each shown as { d, i } (i)}
          {@const s = last?.devices[i]}
          <span class="pair-group" style:--c={`var(--dev-${i % 6})`}>
            <span class="sw" aria-hidden="true"></span><span class="gname">{d.name}</span>
            <span class="pair">now <b class="num">{s?.queued_s == null ? 'idle' : ms(s.queued_s)}</b></span>
            <span class="pair">least <b class="num" class:warnText={s?.min_queued_s != null && s.min_queued_s < hello.min_queue_time_s}>{ms(s?.min_queued_s)}</b></span>
            <span class="pair">below {ms(hello.min_queue_time_s)} for <b class="num" class:faultText={(s?.below_guarantee_s ?? 0) > 0}>{fmt(s?.below_guarantee_s, 2, 's')}</b></span>
          </span>
        {/each}
      </span>
    {/snippet}
    <TimeChart {view} label="Motion queued on the device, least per interval (dashed: least since the run started)" series={queueSeries} thresholds={guarantee} unit="ms" height={318} yCap={Math.max(hello.min_queue_time_s * 6, hello.max_planned_ahead_s * 1.25) * 1e3} empty="No motion queued (idle or heating)" />
  </Panel>

  <Panel title="Toolhead" span={4}>
    <XYTrace {view} />
  </Panel>

  <Panel title="Segment queues" span={6}>
    {#snippet aside()}<span class="legend">segments queued / depth <i class="k dev"></i> empty → full · grey: no run</span>{/snippet}
    {#each shown as { d, i } (i)}
      <div class="sub">
        <h3 style:--c={`var(--dev-${i % 6})`}><span class="sw" aria-hidden="true"></span>{d.name} <small>depth {d.queue_depth} segments</small></h3>
        <HeatStrip {view} dev={i} />
      </div>
    {/each}
  </Panel>

  <Panel title="Motors" span={6}>
    <TimeChart {view} label="Step rate per motor (1 s mean, signed by direction)" series={stepSeries} unit="k steps/s" digits={1} yMin={0} height={196} empty="No steps in this window" />
  </Panel>

  <Panel title="Motion" wide>
    {#snippet aside()}
      <span class="stats">
        <span class="pair">merged <b class="num">{pct(last?.motion.merged_share, 1)}</b></span>
        <span class="pair">window <b class="num">{last?.motion.window ?? dash}</b> moves</span>
        <span class="pair">pending <b class="num">{last?.motion.pending ?? dash}</b></span>
        <span class="pair">moves <b class="num">{last?.motion.moves ?? dash}</b></span>
      </span>
    {/snippet}
    <div class="charts four">
      <TimeChart {view} label="Toolhead speed" series={[{ id: col.speed, label: 'speed', color: c.text2, width: 1.25, fill: true }]} unit="mm/s" />
      <div class="stack">
        <TimeChart {view} label="Segments sent per second (1 s mean)" series={segSeries} thresholds={segLimits} thresholdsInScale={false} unit="/s" />
        <div class="gauges">
          {#each shown as { d, i } (i)}
            {@const lim = d.seg_rate_link_per_s}
            {@const r = latest(col.dev(i, 'segps'))}
            {@const u = lim && r != null ? r / lim : null}
            <div class="gauge" title="{d.name}: {si(r)}/s of the {d.link} link's {si(lim)}/s">
              <span class="gname"><span class="sw" style:--c={`var(--dev-${i % 6})`} aria-hidden="true"></span>{d.name} link use</span>
              <span class="track"><span class="fill" class:warn={(u ?? 0) > 0.7} style:width="{Math.min(1, u ?? 0) * 100}%" style:--c={`var(--dev-${i % 6})`}></span></span>
              <span class="num v">{u == null ? dash : pct(u, u < 0.1 ? 1 : 0)}</span>
            </div>
          {/each}
        </div>
      </div>
      <TimeChart
        {view}
        label="Planned ahead of the devices"
        series={[{ id: col.ahead, label: 'ahead', color: c.text2, width: 1.25, fill: true }]}
        thresholds={[{ value: hello.max_planned_ahead_s, label: `lookahead ${hello.max_planned_ahead_s} s`, color: c.text3 }]}
        unit="s"
        digits={2}
      />
      <TimeChart {view} label="Pieces merged into longer segments" series={[{ id: col.merged, label: 'merged', color: c.text2, k: 100, width: 1.25, fill: true }]} unit="%" yMax={100} digits={1} />
    </div>
  </Panel>

  <Panel title="Thermal" wide>
    <div class="charts three">
      <TimeChart {view} label="Temperature (dashed: target)" series={tempSeries} unit="°C" height={170} />
      <TimeChart {view} label="Heater duty" series={dutySeries} unit="%" yMax={100} height={170} />
      {#if hello.fans.length}
        <div>
          <div class="caption">Fans</div>
          <ul class="fans">
            {#each hello.fans as f, k (f)}
              {@const s = last?.fans[k]}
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
  </Panel>

  <Panel title="Links and clocks" wide>
    <div class="charts three">
      <TimeChart {view} label="Link throughput (solid: to the device; dashed: from it; 1 s mean)" series={linkSeries} unit="kB/s" digits={1} />
      <TimeChart {view} label="Clock exchange round trip (1 s mean)" series={rttSeries} unit="µs" />
      <TimeChart {view} label="Clock uncertainty (1 s mean)" series={uncSeries} unit="µs" digits={1} />
    </div>
    <table class="links">
      <thead>
        <tr><th>Device</th><th>Link</th><th class="num">Tx msg/s</th><th class="num">Rx msg/s</th><th class="num">Drift</th><th class="num">RTT (min)</th><th class="num">Drops</th><th>State</th></tr>
      </thead>
      <tbody>
        {#each shown as { d, i } (i)}
          {@const s = last?.devices[i]}
          {@const drops = s ? s.link.prio_failed + s.link.alive_dropped + s.link.stop_dropped + s.link.inbox_dropped : 0}
          <tr>
            <td data-l="Device"><span class="sw" style:--c={`var(--dev-${i % 6})`} aria-hidden="true"></span>{d.name}</td>
            <td data-l="Link">{d.link}</td>
            <td data-l="Tx msg/s" class="num">{si(latest(col.dev(i, 'txmps')))}</td>
            <td data-l="Rx msg/s" class="num">{si(latest(col.dev(i, 'rxmps')))}</td>
            <td data-l="Drift" class="num">{fmt(s?.clock.ppm, 2, 'ppm')}</td>
            <td data-l="RTT (min)" class="num">{fmt(s?.clock.rtt_us, 0)} ({fmt(s?.clock.min_rtt_us, 0)}) µs</td>
            <td data-l="Drops" class="num" class:warnText={drops > 0} title="stop/keepalive write failures, keepalives and stops dropped, unread datagrams">{drops}</td>
            <td data-l="State" class:faultText={!!s?.link.failed}>{s?.link.failed ?? 'ok'}</td>
          </tr>
        {/each}
      </tbody>
    </table>
    <p class="foot num">Stop relay: {last?.relay.stops ?? 0} stops, {last?.relay.alive_forwarded ?? 0} keepalives forwarded.</p>
  </Panel>

  <Panel title="Events" span={6}>
    {#snippet aside()}<span>{meta.events.length} · select one to zoom to it</span>{/snippet}
    {#if meta.events.length}
      <ol class="events">
        {#each meta.events as e (`${e.t_s}|${e.source}|${e.message}`)}
          <li>
            <button class="ev {eventCol(e.level)}" onclick={() => zoomToEvent(e.t_s)}>
              <span class="t num">{clock(e.t_s)}</span>
              <span class="lvl">{e.level}</span>
              <span class="src">{e.source}</span>
              <span class="msg">{e.message}</span>
            </button>
          </li>
        {/each}
      </ol>
    {:else}
      <p class="empty">No events yet: state changes, job changes, warnings and faults appear here.</p>
    {/if}
  </Panel>

  <Panel title="Host cost" span={6}>
    {#snippet aside()}
      <span class="stats">
        <span class="pair">last <b class="num">{fmt(last?.tap.hold_us, 1, 'µs')}</b></span>
        <span class="pair">max <b class="num" class:warnText={(last?.tap.hold_max_us ?? 0) > 500}>{fmt(last?.tap.hold_max_us, 1, 'µs')}</b></span>
        <span class="pair">tap clients <b class="num">{last?.tap.clients ?? dash}</b></span>
      </span>
    {/snippet}
    <TimeChart
      {view}
      label="Machine lock held by the telemetry tap per snapshot"
      series={[
        { id: col.hold, label: 'hold', color: c.text2, width: 1.25, fill: true },
        { id: col.holdMax, label: 'max so far', color: c.text3, dash: [3, 3], width: 1 },
      ]}
      thresholds={[{ value: 500, label: 'budget 500 µs (hardware test 141)', color: c.warn }]}
      thresholdsInScale={false}
      unit="µs"
      digits={1}
      height={170}
    />
  </Panel>
</div>
{/key}
{/if}

<style>
  .banner {
    padding: var(--s3) var(--s4);
    border-radius: var(--r);
    margin-bottom: var(--s4);
    border: 1px solid var(--fault);
    color: var(--fault);
    background: color-mix(in srgb, var(--fault) 10%, var(--surface));
  }
  .banner.warn {
    border-color: var(--warn);
    color: var(--warn);
    background: color-mix(in srgb, var(--warn) 10%, var(--surface));
  }
  .status {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1.4fr);
    gap: var(--s4) var(--s5);
    align-items: start;
    margin-bottom: var(--s3);
  }
  .who {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
  }
  h1 {
    margin: 0;
    font-size: var(--f-xl);
    font-weight: 650;
    overflow-wrap: anywhere;
  }
  .chip,
  .conn {
    font-size: var(--f-sm);
    padding: 2px var(--s2);
    border-radius: 999px;
    border: 1px solid var(--border);
    color: var(--text-2);
    white-space: nowrap;
  }
  .chip.ok {
    color: var(--ok);
    border-color: color-mix(in srgb, var(--ok) 40%, var(--border));
  }
  .chip.warn,
  .conn.warn {
    color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 50%, var(--border));
  }
  .chip.fault {
    color: var(--fault);
    border-color: color-mix(in srgb, var(--fault) 50%, var(--border));
  }
  .conn {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .conn .dot {
    width: 8px;
    height: 8px;
    border-radius: 50%;
    background: var(--text-3);
  }
  .conn.ok .dot {
    background: var(--ok);
    box-shadow: 0 0 0 3px color-mix(in srgb, var(--ok) 25%, transparent);
  }
  .conn.warn .dot {
    background: var(--warn);
  }
  .job {
    min-width: 0;
  }
  .job.idle {
    color: var(--text-3);
    align-self: center;
  }
  .jobline {
    display: flex;
    gap: var(--s3);
    align-items: baseline;
    min-width: 0;
  }
  .file {
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    min-width: 0;
  }
  .jstate {
    color: var(--text-2);
    font-size: var(--f-sm);
    white-space: nowrap;
  }
  .progress {
    height: 6px;
    border-radius: 3px;
    background: var(--surface-2);
    margin: var(--s2) 0;
    overflow: hidden;
  }
  .progress span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .facts {
    display: grid;
    grid-template-columns: repeat(6, auto);
    gap: var(--s1) var(--s4);
    margin: 0;
    justify-content: start;
  }
  .facts div {
    min-width: 0;
  }
  dt {
    font-size: var(--f-xs);
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.05em;
  }
  dd {
    margin: 0;
    font-size: var(--f-md);
    white-space: nowrap;
  }
  .toolbar {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
    padding: var(--s2) 0 var(--s3);
    margin-bottom: var(--s3);
    border-bottom: 1px solid var(--border);
  }
  .seg {
    display: inline-flex;
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
  }
  .seg button {
    border: 0;
    background: var(--surface);
    padding: 4px var(--s3);
    font-size: var(--f-sm);
    color: var(--text-2);
    cursor: pointer;
  }
  .seg button + button {
    border-left: 1px solid var(--border);
  }
  .seg button[aria-pressed='true'] {
    background: var(--surface-2);
    color: var(--text);
    font-weight: 600;
  }
  .btn,
  .dev {
    border: 1px solid var(--border);
    background: var(--surface);
    border-radius: 6px;
    padding: 4px var(--s3);
    font-size: var(--f-sm);
    color: var(--text-2);
    cursor: pointer;
  }
  .btn[aria-pressed='true'] {
    background: color-mix(in srgb, var(--warn) 14%, var(--surface));
    color: var(--warn);
    border-color: color-mix(in srgb, var(--warn) 50%, var(--border));
  }
  .devs {
    display: inline-flex;
    gap: var(--s2);
    flex-wrap: wrap;
  }
  .dev {
    display: inline-flex;
    align-items: center;
    gap: 6px;
  }
  .dev[aria-pressed='false'] {
    opacity: 0.5;
    text-decoration: line-through;
  }
  .sw {
    display: inline-block;
    width: 10px;
    height: 10px;
    border-radius: 3px;
    background: var(--c, var(--text-3));
    margin-right: 6px;
    vertical-align: -1px;
  }
  .dev .sw {
    margin-right: 0;
  }
  .hint {
    font-size: var(--f-sm);
    color: var(--text-3);
    margin-left: auto;
  }
  .dropped {
    color: var(--warn);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(12, minmax(0, 1fr));
    gap: var(--s4);
    align-items: start;
  }
  .charts {
    display: grid;
    gap: var(--s4);
  }
  .charts.four {
    grid-template-columns: repeat(4, minmax(0, 1fr));
  }
  .charts.three {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
  @media (max-width: 1100px) {
    .charts.four {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  @media (max-width: 700px) {
    .charts.four,
    .charts.three {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .caption {
    font-size: var(--f-sm);
    color: var(--text-2);
    margin-bottom: var(--s2);
  }
  .stack {
    display: flex;
    flex-direction: column;
    gap: var(--s2);
    min-width: 0;
  }
  .gauges {
    display: grid;
    gap: 2px;
  }
  .gauge {
    display: grid;
    grid-template-columns: 7.5rem minmax(0, 1fr) 3.5rem;
    gap: var(--s2);
    align-items: center;
    font-size: var(--f-xs);
    color: var(--text-2);
  }
  .gauge .track {
    height: 6px;
    border-radius: 3px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .gauge .fill {
    display: block;
    height: 100%;
    background: var(--c);
  }
  .gauge .fill.warn {
    background: var(--warn);
  }
  .gauge .v {
    text-align: right;
    color: var(--text);
  }
  .waiting {
    margin: var(--s6, 3rem) auto;
    max-width: 38rem;
    text-align: center;
    color: var(--text-2);
  }
  .waiting h2 {
    color: var(--text);
    font-size: var(--f-lg, 1.25rem);
  }
  .strip {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(9.5rem, 1fr));
    gap: var(--s2);
    margin-bottom: var(--s3);
  }
  .tile {
    background: var(--surface);
    border: 1px solid var(--border);
    border-left: 3px solid var(--text-3);
    border-radius: var(--r);
    padding: var(--s2) var(--s3) 4px;
    min-width: 0;
  }
  .tile.ok {
    border-left-color: var(--ok);
  }
  .tile.warn {
    border-left-color: var(--warn);
    background: color-mix(in srgb, var(--warn) 7%, var(--surface));
  }
  .tile.fault {
    border-left-color: var(--fault);
    background: color-mix(in srgb, var(--fault) 9%, var(--surface));
  }
  .tl {
    font-size: var(--f-xs);
    color: var(--text-3);
    text-transform: uppercase;
    letter-spacing: 0.04em;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .tl .sw {
    width: 8px;
    height: 8px;
    margin-right: 4px;
    vertical-align: 0;
  }
  .tv {
    font-size: var(--f-xl);
    font-weight: 650;
    line-height: 1.2;
    white-space: nowrap;
  }
  .tile.warn .tv {
    color: var(--warn);
  }
  .tile.fault .tv {
    color: var(--fault);
  }
  .ts {
    font-size: var(--f-xs);
    color: var(--text-2);
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .pair-group {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--s3);
  }
  .gname {
    font-weight: 600;
    color: var(--text);
  }
  .pair {
    white-space: nowrap;
    color: var(--text-3);
  }
  .paused {
    color: var(--warn);
  }
  .stats {
    display: inline-flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s4);
  }
  .stat {
    white-space: nowrap;
  }
  b {
    font-weight: 600;
    color: var(--text);
  }
  .warnText,
  b.warnText {
    color: var(--warn);
  }
  .faultText {
    color: var(--fault);
  }
  .sub h3 {
    font-size: var(--f-sm);
    font-weight: 600;
    margin: 0 0 var(--s2);
  }
  .sub small {
    color: var(--text-3);
    font-weight: 400;
    margin-left: var(--s2);
  }
  .legend {
    display: inline-flex;
    align-items: center;
    gap: var(--s1);
    font-size: var(--f-xs);
  }
  .k {
    display: inline-block;
    width: 10px;
    height: 10px;
    border-radius: 2px;
    margin-left: var(--s2);
  }
  .k.fault {
    background: var(--fault);
  }
  .k.warn {
    background: var(--warn);
  }
  .k.dev {
    background: linear-gradient(90deg, color-mix(in srgb, var(--dev-0) 30%, transparent), var(--dev-0));
  }
  table {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--f-sm);
  }
  th {
    text-align: left;
    font-weight: 500;
    color: var(--text-3);
    font-size: var(--f-xs);
    text-transform: uppercase;
    letter-spacing: 0.04em;
    padding: var(--s1) var(--s2);
    border-bottom: 1px solid var(--border);
    white-space: nowrap;
  }
  td {
    padding: var(--s1) var(--s2);
    border-bottom: 1px solid var(--grid);
    white-space: nowrap;
  }
  th.num,
  td.num {
    text-align: right;
  }
  @media (max-width: 700px) {
    .links thead {
      display: none;
    }
    .links tr {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      gap: 0 var(--s3);
      padding: var(--s2) 0;
      border-bottom: 1px solid var(--border);
    }
    .links td {
      border: 0;
      padding: 1px 0;
      display: flex;
      justify-content: space-between;
      gap: var(--s2);
      text-align: right;
    }
    .links td::before {
      content: attr(data-l);
      color: var(--text-3);
      font-size: var(--f-xs);
      text-align: left;
    }
  }
  .foot {
    margin: 0;
    font-size: var(--f-xs);
    color: var(--text-3);
  }
  .fans {
    list-style: none;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--s1);
  }
  .fans li {
    display: grid;
    grid-template-columns: 7.5rem minmax(0, 1fr) 6.5rem;
    gap: var(--s2);
    align-items: center;
    font-size: var(--f-sm);
  }
  .fname {
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .fans .track {
    height: 8px;
    border-radius: 4px;
    background: var(--surface-2);
    overflow: hidden;
  }
  .fans .fill {
    display: block;
    height: 100%;
    background: var(--text-3);
  }
  .fans .v {
    text-align: right;
  }
  .fans .held {
    margin-left: 0.5em;
    color: var(--text-3, var(--text-2));
    font-size: 0.85em;
  }
  .events {
    list-style: none;
    margin: 0;
    padding: 0;
    height: 13.5rem;
    overflow-y: auto;
  }
  .ev {
    display: grid;
    grid-template-columns: 4.5rem 3rem 5rem minmax(0, 1fr);
    gap: var(--s2);
    width: 100%;
    text-align: left;
    background: none;
    border: 0;
    border-bottom: 1px solid var(--grid);
    padding: var(--s1) 0;
    font-size: var(--f-sm);
    cursor: pointer;
  }
  .ev:hover {
    background: var(--surface-2);
  }
  .ev .t {
    color: var(--text-2);
  }
  .ev .lvl {
    color: var(--text-3);
  }
  .ev.warn .lvl {
    color: var(--warn);
    font-weight: 600;
  }
  .ev.fault .lvl,
  .ev.fault .msg {
    color: var(--fault);
    font-weight: 600;
  }
  .ev .src {
    color: var(--text-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .ev .msg {
    overflow-wrap: anywhere;
  }
  .empty {
    color: var(--text-3);
    margin: 0;
  }
  @media (max-width: 900px) {
    .status {
      grid-template-columns: 1fr;
    }
    .facts {
      grid-template-columns: repeat(3, auto);
    }
    .hint {
      margin-left: 0;
      flex-basis: 100%;
    }
  }
  @media (max-width: 480px) {
    .ev {
      grid-template-columns: 3.5rem 2.6rem minmax(0, 1fr);
    }
    .ev .src {
      display: none;
    }
    .fans li {
      grid-template-columns: 6rem minmax(0, 1fr) 5.5rem;
    }
  }
</style>
