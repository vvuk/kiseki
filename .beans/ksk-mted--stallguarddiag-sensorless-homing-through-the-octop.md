---
# ksk-mted
title: StallGuard/DIAG sensorless homing through the Octopus DIAG jumpers
status: completed
type: feature
priority: normal
created_at: 2026-11-28T05:21:46Z
updated_at: 2026-12-02T12:00:00Z
---

Deferred from ksk-4jsr (socket lines). See docs/tmc2209.md 'Socket lines' and 'Not done'.

## Progress (2026-11-27, branch `sensorless`)

- [x] Config `endstop stall="<stepper>" threshold=N` with validation
- [x] Host: TPWMTHRS/TCOOLTHRS/SGTHRS in `tmc2209::apply`; `tstep`
- [x] Machine: sensorless homing sequence, SpreadCycle switch and restore
- [x] Simulator: StallGuard DIAG model with fault injection; tests
- [x] Trident example on sensorless X/Y; docs; hardware tests 137-140
- [ ] Review, then hardware tests 137-140

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 137 (ksk-pmoc, todo)
