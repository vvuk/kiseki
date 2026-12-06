---
# ksk-cibe
title: 'Sensorless homing: refuse or guard stall= on a Z axis (motor released for the driver switch could drop)'
status: todo
type: task
priority: normal
created_at: 2026-12-06T07:33:15Z
updated_at: 2026-12-06T17:55:01Z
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
- [ ] Open: lift the refusals once the current and the chopper can change on
  an enabled motor at standstill (blt-esok). X and Y are still treated as
  carrying no load when released.
