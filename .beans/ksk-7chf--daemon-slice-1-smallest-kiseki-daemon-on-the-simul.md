---
# ksk-7chf
title: 'Daemon slice 1: smallest kiseki-daemon on the simulator (state, console G-code, start/pause/cancel a print, estop) with CLI and web clients'
status: in-progress
type: task
priority: normal
created_at: 2026-11-30T21:04:30Z
updated_at: 2026-11-30T21:59:33Z
parent: ksk-a7ay
---

docs/daemon-proposal.md, section 9 slice 1 (sections 1-4 and 8 for the design). Do not start before the user has answered the decisions of section 10.

Two branches:

- [ ] Branch A (shared foundation, first): move HTTP upgrade and static files from crates/kiseki-monitor/src/web.rs into a new crate kiseki-httpd, no behaviour change
- [ ] kiseki-api: request/response/notification/error types, hello, method classes (queued, immediate, read), fixture test
- [ ] kiseki-daemon core on kiseki-time: session, command queue (FIFO, bound 64), intake thread (immediate commands, reads), publisher (state document, events, console, job topics), DaemonHandle
- [ ] Link source: simulator (SimPrinter::spawn) and real (open_links_with); slice 1 is verified on the simulator only
- [ ] Methods: state.get, subscribe/unsubscribe, gcode.run, machine.home/enable/disable/recover, files.list, job.start/pause/resume/cancel, estop
- [ ] Server: Unix socket (JSON lines, mode 0600) and WebSocket /api/ws on loopback with the Origin check; bounded outbound queues that never block the core
- [ ] Telemetry tap started as kiseki-cli print does; tap survives a session change (kiseki-machine/src/telemetry.rs)
- [ ] Check whether Monitor::notify_all from a non-participant is sound in a virtual world (the design polls every 10 ms and does not need it)
- [ ] kiseki-cli --daemon [SOCK] status|gcode|print|pause|resume|cancel|estop
- [ ] web: #/control route (state, console, start/pause/cancel, stop), types.ts checked against the kiseki-api fixture
- [ ] Virtual-time tests through DaemonHandle (scenarios in section 8); one real-time socket smoke test
- [ ] Docs: host-architecture.md, monitor.md, web/README.md, user guide page, AGENTS.md status and repo map; decisions rows to impl
