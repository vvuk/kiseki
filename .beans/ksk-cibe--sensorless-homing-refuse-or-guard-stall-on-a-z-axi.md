---
# ksk-cibe
title: 'Sensorless homing: refuse or guard stall= on a Z axis (motor released for the driver switch could drop)'
status: completed
type: task
priority: normal
created_at: 2026-12-06T07:33:15Z
updated_at: 2026-12-07T09:01:09Z
blocked_by:
    - ksk-k5sd
---

From ksk-9dz8 (deferred there, raised in the review of blt-mupm, m5): the homing of a stall axis releases the DIAG motor for the StealthChop switch, and with `current=` every motor of the axis, for the register writes (the device refuses writes on an enabled motor). On a Z axis whose bed or gantry drops when unpowered that release could let it fall. Decide: refuse `stall=` on Z (or on Z with a SpreadCycle driver or `current=`), or change the current without release (see blt-esok, changing run/hold current on an enabled motor at standstill).

**Interim (ksk-9dz8 fix round):** `current=` on a Z stall axis is now a config error (`kiseki-config` `resolve_stall`, test `sensorless_homing_current_on_z_is_refused`, docs/config.md). With `current=` every motor of the axis is released twice (setup, and the restore after the retract, when the axis is already marked homed), which would widen the release from the one SpreadCycle DIAG motor to every Z motor. Still open here: `stall=` on Z without `current=` (the SpreadCycle DIAG motor's release) and whether to lift the refusal once the current can change without a release (blt-esok). X and Y are treated as carrying no load when released; a machine whose X or Y does (an inclined or vertical axis) would need the same guard.


## Interim 2 (2026-12-06): stall= on Z with a SpreadCycle stepper refused

- [x] Refuse the case where the homing would release a Z motor:
  `kiseki-config` `resolve_stall` now also refuses `stall=` on Z when
  the DIAG stepper is in `driver-mode "spreadcycle"` (it would be released
  for the switch to StealthChop and back after Z is homed); `current=` on Z
  stays refused. A StealthChop Z stall stepper without `current=` is
  accepted: the machine's `home_stall_run` plans no driver change for it
  (StallGuard settings are in its bring-up setup), so nothing is released.
  Test: `sensorless_homing_current_on_z_is_refused` (SpreadCycle refused
  without `current=`, StealthChop accepted, StealthChop with `current=`
  refused). Docs: `docs/config.md`, `docs/tmc2209.md`,
  `docs/user/05-printer-configuration.md`. No config under `configs/`
  uses `stall=` on Z. User-visible: a config that homed a SpreadCycle Z
  sensorlessly now fails to load (choice flagged for the user).
- [x] Open: lift the refusals once the current and the chopper can change on
  an enabled motor at standstill (blt-esok). X and Y are still treated as
  carrying no load when released.

## User 2026-12-06: lift both refusals once ksk-k5sd lands

User 2026-12-06: lift both refusals once ksk-k5sd lands (no motor is
released any more). Since ksk-k5sd the homing changes the current and the
chopper with the motors kept enabled, so neither stall= on Z with a
SpreadCycle DIAG stepper nor current= on Z releases a Z motor. The config
messages still give the release as the reason (kiseki-config stall.rs),
which is no longer true once ksk-k5sd lands; they go with the refusals.

- [x] Lift both Z refusals in kiseki-config resolve_stall (stall= on Z with a SpreadCycle DIAG stepper; current= on Z), their test sensorless_homing_current_on_z_is_refused and the docs (config.md, tmc2209.md, user 03), after ksk-k5sd has landed


## Summary of Changes

Both Z refusals lifted (ksk-k5sd landed: the homing changes chopper and current with every motor enabled).

- kiseki-config resolve_stall (stall.rs): no longer refuses stall= on Z with a SpreadCycle DIAG stepper nor current= on a Z stall axis; current= on Z is checked as on X/Y (run-current, max-current, TMC2209 limit). The stale 'would be released' messages went with the refusals.
- Tests: sensorless_homing_current_on_z_is_refused replaced by sensorless_homing_on_z_is_accepted (SpreadCycle and StealthChop, each with and without current=; current above the Z run current still refused). New sim end-to-end z_homes_sensorless_with_a_homing_current_and_never_releases_a_z_motor (kiseki-machine/tests/sensorless.rs): Trident Z homed on z-rear's DIAG (SpreadCycle, current=0.3): ENABLE of all three Z motors sampled through the homing never inactive, release counters 0, every Z motor at 0.3 A (set and CS_ACTUAL) mid-approach and back at 0.6 A afterwards, z-rear StealthChop and back, the other Z motors' GCONF untouched.
- Remaining release (not a routine path): a retune that fails after its first write releases that one motor and faults the machine, then faulted-release-timeout releases all; documented in docs/config.md, docs/tmc2209.md ('Z axis' paragraph), docs/user/02 (release list) and user 03 (sensorless homing).
- Docs: config.md (Z paragraph, error list), tmc2209.md, host-architecture.md, user 02 and 03, dev/12-status.md; decisions.md: the user decision of 2026-12-06.
- hwtest 298 (ksk-k1fb): scope note for Z (same code path; Trident homes Z on its probe). No new hwtest.

Review fix round:

- Sensorless Z homing now moves to `xy-position` (X and Y homed, at the current Z, no Z hop) before the drivers are set up, exactly as the switch path: shared `Inner::move_to_homing_xy` (homing.rs). Tests: the Z e2e test asserts X/Y at the driver setup, mid-approach and at the end (failed before: homed at 240, 240); halt_during_the_sensorless_z_approach_keeps_every_z_motor_enabled; the config current= limit checked on every Z motor.
- decisions.md keeps only the lift as the user decision; the failure behaviour of a part-way retune is described in tmc2209.md and config.md as the implementation's behaviour.
- clippy collapsible_if in kiseki-config stall.rs fixed.

User decisions 2026-12-07 (second round):

- A Z retune failing after its first write releases that motor and faults, as any driver fault: recorded in decisions.md "Safety: motors"; tmc2209.md and config.md cite it.
- STALLGUARD_TUNE AXIS=Z tunes in place (no X/Y move, no X/Y-homed refusal); test stall_tune_on_z_does_not_move_x_or_y.
- Delta review D1: `home` with Z named and a Z `xy-position` is refused while an eddy calibration session is open (it moves X/Y), switch and sensorless path alike; test z_homing_at_xy_position_is_refused_while_a_calibration_session_is_open (kiseki-machine/tests/probe.rs).
