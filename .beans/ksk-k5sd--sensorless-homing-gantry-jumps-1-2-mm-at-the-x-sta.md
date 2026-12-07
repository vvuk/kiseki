---
# ksk-k5sd
title: 'Sensorless homing: gantry jumps 1-2 mm at the X stall; avoid releasing motors around the current/SpreadCycle restore'
status: in-progress
type: bug
priority: high
created_at: 2026-12-07T05:43:51Z
updated_at: 2026-12-07T05:46:44Z
---

Trident 2026-12-06: when X stalls the gantry often jumps back about 1 mm, sometimes 2 mm. Candidates: belt wind-up during the ~0.8 mm (4 full step) rotor lag before DIAG fires, and the brief disable/re-enable of each motor around the homing current and SpreadCycle restore (ksk-9dz8): released, the stored belt tension moves the gantry, and re-enable snaps the rotor. Check the datasheet for changing IHOLD_IRUN and en_SpreadCycle at standstill without disabling the driver; observe whether the jump happens at the knock or at the restore. Also: the host prints no stop data for a homing (stop latency, trigger position), which hwtests 133/138 expect. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Plan (user request 2026-12-06: switch current and chopper with the motor kept enabled)

User 2026-12-06: the release around the homing current / SpreadCycle switch causes motion as the motors release; the TMC2209 supports changing IRUN and the chopper while enabled, so do that. Supersedes blt-esok for the homing case.

- [ ] device: allow the needed driver writes on an enabled, idle motor (still refused while moving); fw-core tests
- [ ] host: a tmc2209 path for an enabled motor (no release, no 'done'); write order that never exceeds the higher of the two currents across a vsense change
- [ ] machine: set_homing_drive uses it; homing and STALLGUARD_TUNE never release a motor
- [ ] tests: sim end to end, the motor never disabled during sensorless homing with current= and with a SpreadCycle DIAG stepper
- [ ] docs (tmc2209.md, decisions.md user decision, status), hwtest bean
- [ ] review, fix round, land

## Observation 2026-12-06 (user)

The gantry moves toward -Y immediately at the X knock (mechanical: belt wind-up during the 4-step lag), so the jump itself is not the restore. But there are several soft echoing knocks both at the stop and again when the retract stops: consistent with the disable/re-enable of each motor in the restore (after the stall and after the retract, which runs at the homing current). Repeatability run 2 (threshold 100): X 10 stalls each exactly 0.80 mm (4 full steps) of lag; Y 0.80-1.00 mm over 8.
