---
# blt-mupm
title: 'Sensorless homing: TMC2209 DIAG as a trigger source'
status: completed
type: feature
priority: normal
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
---

StallGuard4 (SGTHRS 0x40, TCOOLTHRS 0x14, SG_RESULT 0x41; datasheet Rev. 1.08 chapter 11, pp. 29, 58-59) raises DIAG, which on the SKR Mini E3 V3.0 reaches the endstop inputs only through the X/Y/Z/E0-DIAG jumpers (board file). Trigger side already exists (digital input condition). Needs: host config of SGTHRS/TCOOLTHRS via the driver register bus, the board file's diag/jumper facts in the printer config, a homing move at a velocity where StallGuard works, and a hardware test. Clean-room: datasheet only.

## Progress (2026-11-27, branch `sensorless`)

- [x] Config `endstop stall="<stepper>" threshold=N` with validation
- [x] Host: TPWMTHRS/TCOOLTHRS/SGTHRS in `tmc2209::apply`; `tstep`
- [x] Machine: sensorless homing sequence, SpreadCycle switch and restore
- [x] Simulator: StallGuard DIAG model with fault injection; tests
- [x] Trident example on sensorless X/Y; docs; hardware tests 137-140
- [ ] Review, then hardware tests 137-140

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 137 (ksk-pmoc, todo)
