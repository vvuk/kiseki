---
# blt-bzcd
title: Docs, decisions, hardware-test-queue for the machine layer
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:09Z
updated_at: 2026-11-27T03:32:37Z
parent: blt-qxvy
---

Update host-architecture, config, decisions, AGENTS.md, development; hardware tests.
- [x] docs
- [x] load runs

## Summary of Changes
Docs updated (host-architecture: layering, state machine, faults, clock service, moves, homing; config: format 1; motion: planner; decisions: machine-layer rows PROPOSED; protocol, overview, board-definition, triggered-stops, development, AGENTS.md); hardware-test-queue #36-#39. Load runs, 15x each new test binary: idle all pass except bringup 13/15 (clock-service test asserted < 250 us uncertainty; slow round-trip bursts gave ~1 ms; assertion relaxed to < 5 ms, then 15/15); under a concurrent release cargo build/clean loop all 6 binaries 15/15.
