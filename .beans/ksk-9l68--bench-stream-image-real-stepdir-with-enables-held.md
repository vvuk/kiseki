---
# ksk-9l68
title: 'Bench stream image: real STEP/DIR with enables held off, host bench command'
status: in-progress
type: task
priority: high
created_at: 2026-11-29T06:55:22Z
updated_at: 2026-11-29T06:55:22Z
---

Firmware feature bench-stream, kiseki-cli bench stream, timing stats request, sim bench device, docs.

- [x] Firmware feature `bench-stream` (enables never written, no driver bus, no heaters/fans, `-bench` version, `SystemInfo::bench`, boot log, LED)
- [x] `kiseki/system/timing` (two pages) from the firmware's own window
- [x] `kiseki-cli bench stream` profiles a-d, refusal on a normal image, tables
- [x] Simulated bench device (`SimConfig::bench`, `--sim-bench`), segment recording, tests
- [x] Docs: fw/README.md, protocol.md, hardware-test-queue.md #163, decisions.md
- [x] Review fix round: thermal chore kept (pin writes skipped, heater/fan requests refused), window-sampled statistics, normal image tick unchanged (fw-core `bench` feature), halt on every exit, second guard (driver info / position), minors
- [ ] Hardware run (#163, coordinator)

## Summary of Changes

See commit; hardware results pending in docs/hardware-test-queue.md #163.
