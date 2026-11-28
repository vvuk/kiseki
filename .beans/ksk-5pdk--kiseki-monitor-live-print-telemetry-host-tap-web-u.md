---
# ksk-5pdk
title: 'kiseki-monitor: live print telemetry (host tap, web UI, TUI)'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T08:37:33Z
updated_at: 2026-11-28T08:50:29Z
---

User request 2026-11-28. Separate tool, not in the host process.

- Host: telemetry tap. Low-priority thread copies existing counters (queue fill per motor, queued time per device, segment rates and limit, planned-ahead, merge share, clock model, link stats, heaters/fans, job progress, events) into snapshots ~20 Hz on a local socket. Non-blocking, drops when no or slow listener, never on the motion path. No HTTP/WebSocket in the host.
- kiseki-monitor: separate binary. Connects to the tap, keeps history, serves a web page with real charts over WebSocket, and has a TUI mode for use over ssh. Record to file and replay.
- Web front end: a proper framework is acceptable (user: a web control and config front end will come later; start small).
- Works with --sim.
- Later phase (wire change): device-side counters (motion tick time vs budget, overruns, step-slot use, CAN ISR delay, main-loop headroom).
- Dispatch after sensorless homing (blt-mupm) lands.
