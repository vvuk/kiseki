---
# ksk-k5sd
title: 'Sensorless homing: gantry jumps 1-2 mm at the X stall; avoid releasing motors around the current/SpreadCycle restore'
status: completed
type: bug
priority: high
created_at: 2026-12-07T05:43:51Z
updated_at: 2026-12-07T08:51:39Z
---

Trident 2026-12-06: when X stalls the gantry often jumps back about 1 mm, sometimes 2 mm. Candidates: belt wind-up during the ~0.8 mm (4 full step) rotor lag before DIAG fires, and the brief disable/re-enable of each motor around the homing current and SpreadCycle restore (ksk-9dz8): released, the stored belt tension moves the gantry, and re-enable snaps the rotor. Check the datasheet for changing IHOLD_IRUN and en_SpreadCycle at standstill without disabling the driver; observe whether the jump happens at the knock or at the restore. Also: the host prints no stop data for a homing (stop latency, trigger position), which hwtests 133/138 expect. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Plan (user request 2026-12-06: switch current and chopper with the motor kept enabled)

User 2026-12-06: the release around the homing current / SpreadCycle switch causes motion as the motors release; the TMC2209 supports changing IRUN and the chopper while enabled, so do that. Supersedes blt-esok for the homing case.

- [x] device: allow the needed driver writes on an enabled, idle motor (still refused while moving); fw-core tests
- [x] host: a tmc2209 path for an enabled motor (no release, no 'done'); write order that never exceeds the higher of the two currents across a vsense change
- [x] machine: set_homing_drive uses it; homing and STALLGUARD_TUNE never release a motor
- [x] tests: sim end to end, the motor never disabled during sensorless homing with current= and with a SpreadCycle DIAG stepper
- [x] docs (tmc2209.md, decisions.md user decision, status), hwtest bean
- [x] review, fix round, land

## Observation 2026-12-06 (user)

The gantry moves toward -Y immediately at the X knock (mechanical: belt wind-up during the 4-step lag), so the jump itself is not the restore. But there are several soft echoing knocks both at the stop and again when the retract stops: consistent with the disable/re-enable of each motor in the restore (after the stall and after the retract, which runs at the homing current). Repeatability run 2 (threshold 100): X 10 stalls each exactly 0.80 mm (4 full steps) of lag; Y 0.80-1.00 mm over 8.

## As built (branch k5sd, 2026-12-06)

- Device (fw-core `LinkCore::driver_request`): writes refused while the
  motor moves (segment queued or stream running); on an enabled idle motor
  only the retune registers (GCONF, GSTAT, IHOLD_IRUN, TPOWERDOWN,
  TPWMTHRS, TCOOLTHRS, SGTHRS, COOLCONF, CHOPCONF, PWMCONF); such a write
  keeps the motor configured if still enabled at its end; a stream start
  under a pending write is refused (`DriverUnconfigured`). No wire change.
- Host: `kiseki_host::tmc2209::retune` / `retune_motor` (only the registers
  that differ; current order never above the higher of old and new across
  a vsense change; chopper order with TPWMTHRS written under
  en_SpreadCycle = 1; MRES and other settings guarded; verified by IFCNT,
  read-back and status).
- Machine: `set_homing_drive(si, from, to)` uses it; the settle wait only
  when the driver ends in StealthChop with a change (datasheet Rev. 1.09
  pp. 38, 45); the dead "faulted machine never re-enables" branch removed.
- hwtests: 298 (ksk-k1fb, Trident homing without release), 297 (ksk-ay84,
  device gate on the SKR and the Manta). hwtest 139 (ksk-pcfg) scrapped as
  superseded. Deferred: ksk-p0ku (homing stop data). The belt wind-up
  candidate for the jump at the knock stays open for hwtest 298 to tell.

## Review fix round (2026-12-06)

- `retune` reads IFCNT after every write and stops at the first lost one
  (a write after a lost one could land on the wrong half of the
  IHOLD_IRUN/vsense pair: up to about 1.8 times the higher current);
  `retune_motor` marks the motor unconfigured on any failure after the
  first write, so the device releases it. Sensorless homing therefore
  releases the one motor whose change or restore failed after a write.
- fw-core: a session-end cancel of a driver write the bus task is running
  keeps it pending (orphaned) until the bus task finishes it; an orphaned
  write leaves the motor unconfigured. A taken read is dropped at once, as
  on main (ksk-1kvk).
- Eddy Z approach: less than one Z microstep of approach left counts as
  exhausted (a sub-microstep residual step was judged by the progress
  check; exposed by the timing shift of the extra IFCNT reads). The mesh
  cruise-speed test samples 20 ms windows (5 ms windows were at the
  microstep quantisation limit).
- Follow-ups: ksk-aqmw (device check of GCONF/CHOPCONF bits on an enabled
  motor), ksk-rpit (enable/write race on context-split devices), ksk-9csh
  (IRUN below 8 in StealthChop).

## Summary of Changes

Sensorless homing and STALLGUARD_TUNE change the TMC2209 run current and the chopper on enabled motors at standstill; no motor is released any more. fw-core allows driver writes on an enabled idle motor (refused while moving; register allow-list; a stream start or enable refused while a write is pending; a write orphaned by a session end stays pending until the bus task finishes it and leaves the motor unconfigured; a taken read is cancelled as before). Host `tmc2209::retune` writes only what changes, checks IFCNT after every write and stops at the first loss, orders the (IRUN, vsense) writes so the current never exceeds max(old, new), keeps MRES, settles 130 ms after a change ending in StealthChop (TMC2209 Rev. 1.09 pp. 23, 38, 45); a failure after the first write releases that one motor and faults. Reviewed, one fix round, two delta reviews; landing gate green (test-gate 2190/2190, test-realtime, firmware block, both Miri lines). Hardware: hwtests 297 (ksk-ay84), 298 (ksk-k1fb); not run on hardware. Deferred: ksk-aqmw, ksk-rpit, ksk-9csh, ksk-p0ku.
