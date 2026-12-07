---
# ksk-pb0t
title: 'Sensorless homing: switch homing current and chopper without releasing the motor'
status: scrapped
type: bug
priority: high
created_at: 2026-12-07T05:46:21Z
updated_at: 2026-12-07T05:46:44Z
---

Sensorless homing with `current=` (and the SpreadCycle->StealthChop switch for the DIAG stepper) releases each motor, rewrites its TMC2209 setup and enables it again (`Inner::set_homing_drive`, crates/kiseki-machine/src/stall.rs). The release lets the rotor move (observed on hardware, user report 2026-12-06). The TMC2209 accepts IHOLD_IRUN, CHOPCONF and GCONF.en_SpreadCycle writes while energised, so switch current and chopper with the motor held: host side a reduced write sequence for an enabled idle motor, device side allow those writes on an enabled but not moving motor (today refused with MotorActive).

- [ ] device: allow the needed driver writes on an enabled, idle motor (still refused while moving); fw-core tests
- [ ] host: tmc2209 'retune' path for an enabled motor (no release, no done), write order that never exceeds the higher of the two currents during a vsense change
- [ ] machine: set_homing_drive uses it; homing and StallGuard tune never release a motor
- [ ] tests (sim end to end: motor never disabled during sensorless homing with current= and spreadcycle)
- [ ] docs (tmc2209.md, triggered-stops/host-architecture as needed, status), hwtest bean
- [ ] review, fix round, land

## Reasons for Scrapping

Duplicate of ksk-k5sd (created before finding it); the plan moved there.
