---
# ksk-a7ay
title: 'Host daemon (kiseki-daemon): long-running process owning the machine, with a local API'
status: todo
type: epic
created_at: 2026-11-30T21:04:22Z
updated_at: 2026-11-30T21:04:22Z
---

Design: docs/daemon-proposal.md (PROPOSAL, 2026-11-30). One process per printer that owns the Machine, serialises commands from several clients, runs one print job, publishes state over a Unix socket and a loopback WebSocket. Threads on kiseki-time, no async runtime. Slices 1-5 in section 9 of the proposal.

Blocked on the user's answers to the eight decisions in section 10 of the proposal (rows in docs/decisions.md, 'Host daemon').

- [ ] User decisions 1-8 recorded as DECIDED in docs/decisions.md
- [ ] Slice 1: smallest daemon on the simulator (child task)
- [ ] Slice 2: real devices and lifecycle (reconnect, reload, signals, estop latency measured, hardware test entries)
- [ ] Slice 3: files, job journal, console lines during a print
- [ ] Slice 4: one front door, token authentication, full control page
- [ ] Slice 5: seams made real (own proposal first)
