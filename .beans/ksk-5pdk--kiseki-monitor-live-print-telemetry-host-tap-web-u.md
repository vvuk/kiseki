---
# ksk-5pdk
title: 'kiseki-monitor: live print telemetry (host tap, web UI, TUI)'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T08:37:33Z
updated_at: 2026-12-02T12:00:00Z
---

User request 2026-11-28. Separate tool, not in the host process.

- Host: telemetry tap. Low-priority thread copies existing counters (queue fill per motor, queued time per device, segment rates and limit, planned-ahead, merge share, clock model, link stats, heaters/fans, job progress, events) into snapshots ~20 Hz on a local socket. Non-blocking, drops when no or slow listener, never on the motion path. No HTTP/WebSocket in the host.
- kiseki-monitor: separate binary. Connects to the tap, keeps history, serves a web page with real charts over WebSocket, and has a TUI mode for use over ssh. Record to file and replay.
- Web front end: a proper framework is acceptable (user: a web control and config front end will come later; start small).
- Works with --sim.
- Later phase (wire change): device-side counters (motion tick time vs budget, overruns, step-slot use, CAN ISR delay, main-loop headroom).
- Dispatch after sensorless homing (blt-mupm) lands.

## Part 1 delivered (2026-11-28, branch `monitor`)

- [x] Host tap: `kiseki-telemetry` stream format (FORMAT 1), sampler in `kiseki-machine/src/telemetry.rs` (20 Hz, nothing without a client, non-blocking sockets, drops for slow clients), hub byte/rx counters, clock RTT, merge counters; `kiseki-cli ... print FILE --telemetry [PATH|ADDR:PORT] [--pace N]`.
- [x] `kiseki-monitor`: reconnecting reader, bounded history, `--record`/`--replay [--speed]`, ratatui TUI (queue chart, per-motor fill heat strip, speed/planned-ahead chart, segment rates vs limit, step rates, links and clocks, thermal chart, events; compact layout at 80x24), render snapshot tests.
- [x] `--web [ADDR]`: `/ws` WebSocket (hello + history + live, the tap's JSON lines) and static files (`--static DIR`; placeholder page).
- [x] Sample stream `crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz`.
- [x] docs/monitor.md, decisions, hardware test 141; follow-up bean ksk-7h4j (device-side and transport counters).

## Part 2 (web front end) needs

- [x] A web UI in `crates/kiseki-monitor/web/` (or a build output served with `--static`): connect to `ws://HOST/ws`, records are `hello`/`snap`/`event` JSON (docs/monitor.md "Stream format"); key snapshots by `seq` (history replay may repeat one); a new `hello` means a new stream (clear).
- [x] Charts at least for: queued motion per device vs `min_queue_time_s`; per-motor `outstanding`/`queue_depth` heat map; speed and `ahead_s`; segments/s vs `seg_rate_link_per_s` (use a 1 s mean: segments come in bursts); clock ppm/uncertainty/rtt; heater temp/target/duty; events list.
- [x] Develop against `kiseki-monitor --replay crates/kiseki-monitor/testdata/trident-sim-print.jsonl.gz --speed 1 --web --plain` (the replay feeds `/ws` exactly like live data) or a live `--sim print ... --telemetry --pace 1`.
- [x] Decide how the UI is built and shipped (framework allowed by the user; embed in the binary or serve a directory).

## Part 2 status (bookmark monweb)

- [x] `web/`: Svelte 5 + TypeScript + Vite + uPlot app shell, monitor page (header, queue health, segment-queue heat strips, toolhead XY, motors, motion, links and clocks, thermal, events, host cost), shared window/pause/zoom with `/history`, synced crosshair, device show/hide, dark/light.
- [x] Typed stream model checked against the Rust types (fixture test `kiseki-monitor --test schema` + type-level check).
- [x] `kiseki-monitor --web` finds `web/dist`; build-instructions page without it; `monitor` status record; replay keeps serving after its end.
- [x] Data-layer tests (vitest) against the sample stream; screenshots at three sizes in both themes.
- [x] Review of part 2 (1 blocker, 5 major, 9 minor, 7 polish); host-side wishes in ksk-tcro.
- [x] Fix round: monitor sessions (a second print resets the page), min/max-preserving thinning everywhere (monitor history, backlog, /history, page), real drops only, one /history request per zoom, legends with latest values, status strip with sparklines, 12-column layout, readable segments/s with link-use gauges, travel dashed, phone table, cache headers, licence names.
- [ ] Delta review of the fix round, then land.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 141 (ksk-u5r3, todo)
