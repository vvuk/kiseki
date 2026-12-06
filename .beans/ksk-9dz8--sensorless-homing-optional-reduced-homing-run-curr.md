---
# ksk-9dz8
title: 'Sensorless homing: optional reduced homing run current'
status: completed
type: feature
priority: normal
created_at: 2026-11-28T08:35:19Z
updated_at: 2026-12-06T07:33:26Z
blocking:
    - ksk-7i67
---

Sensorless homing hits the frame at the full print run current (twice on the retry path). Add an optional `homing-current` for the stall stepper (applied with the StealthChop switch, restored after). Datasheet Rev. 1.09 11.4 (p. 59): the current influences the SGTHRS threshold, so the threshold must be tuned at the homing current and the current must not change between tuning and homing. Consider refusing `stall=` on a Z axis with a SpreadCycle driver (it would be released for the switch and could drop). From the review of blt-mupm (m5).


Hardware: hwtest 275 (ksk-7i67): the homing current applied and restored on the Trident's belt drivers; tuning at the homing current is hwtest 138 (ksk-kd6v). Deferred: ksk-cibe (stall= on Z and the release for the driver switch).

## Summary of Changes

- Config: `endstop stall="<stepper>" threshold=N current=A` (optional). `current` is the RMS run current of **every motor of the axis** (CoreXY: A and B) during the homing; validated > 0 (<= 10), <= each axis motor's run-current, max-current and its TMC2209 limit, refused on Z (ksk-cibe), every axis motor needs a UART TMC2209; a switch endstop takes none (unknown property). `StallConfig::current`; summary line shows it.
- Machine (`stall.rs`): the homing sets up each axis motor (DIAG motor: StealthChop switch if SpreadCycle, plus the current; others: current only) through `set_homing_drive` (generalised `set_stall_chopper`; full `tmc2209::setup`, verified by IFCNT, IHOLD_IRUN included), runs the approach(es) and retract at the homing current, then restores every motor set up, in reverse, on every exit (success, missed stall, early stall twice, overshoot, abort/halt, device fault, link loss). DIAG active at standstill is refused before any setup. A failed setup before release is a refusal (earlier motors restored); after release, or a failed restore, a fault naming the motor and what was not restored; `Inner::drivers_stale` then makes `recover` release all motors and stop at Connected (drivers configured again before any enable; `configure` clears it). `driver_settings` takes a run-current override.
- Sim: `SimTmc2209::cs_actual()` (CS_ACTUAL as read).
- Trident config: X/Y `threshold=100 current=0.4` (owner's pair, VERIFY under hwtest 138); A/B microsteps 128 -> 32 (160 per mm).
- Tests: sensorless.rs (homing current during the move on both motors, IRUN and CS_ACTUAL; restore after success, missed stall, early stall twice, DIAG active at standstill (no change), abort, halt, device fault, link loss; failed restore of B and of A -> fault, recover -> Connected, enable refused, configure restores; no current -> only the chopper), config.rs `sensorless_homing_current`; print.rs Trident at 160 steps/mm; gcode_offset Z tilt corrections compared within two Z microsteps (derived from the config, 0.000625 mm) instead of exactly.
- Docs: config.md, tmc2209.md, host-architecture.md, dev/08, dev/12-status, user guide 05 and 06. hwtests 133, 136, 138 updated; hwtest 275 added.
- Fix round (review findings 1-7): tests assert the current in amps decoded from IRUN / CS_ACTUAL with CHOPCONF.vsense and the sense resistor (a restore leaving vsense at the homing value fails them; `SimTmc2209::set_raw` to model it); `current=` above an axis motor's run current and on a Z stall axis are config errors; a halt or abort during the final restore makes `home` return the fault instead of Ok; the setup-failure test checks the first motor's restore, recover -> Connected and re-setup; hwtest 275 reads CHOPCONF.vsense with CS_ACTUAL, expected values stated; docs/tmc2209.md names `driver status` and `driver read <motor> chopconf`.
