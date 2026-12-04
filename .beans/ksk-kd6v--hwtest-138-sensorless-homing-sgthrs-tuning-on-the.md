---
# ksk-kd6v
title: "hwtest 138: Sensorless homing: SGTHRS tuning on the Trident"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 138 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 138" or "#138" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** the `threshold=80` VERIFY placeholders and the 50 mm/s
  homing speed of the Trident example; TCOOLTHRS at half the homing speed.
- **Equipment:** the Trident, head in the middle, hand on the power switch;
  start with a LOW threshold (e.g. 40: less sensitive) so a missed stall
  is the failure mode, not a false one.
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-octopus-ebb36.kdl` running, from a second
  terminal `kiseki-cli enable` and `kiseki-cli home x` (after each
  `threshold` edit `kiseki-cli reload`, which brings the session up again
  with the motors released, then `kiseki-cli enable`); raise `threshold` in steps of 10 until X stops at the
  end on the first contact without a loud knock; note the value; then raise
  it until homing fails with "before the move reached its speed" or stops
  mid-travel (too sensitive); set the final value between the two
  (datasheet 11.2: check 75 % to 150 % of the speed). Repeat for Y. Then
  home ten times each and record `M114` (`kiseki-cli gcode M114`) repeatability with a dial
  indicator or by jogging to a fixed mark.
- **Expected:** a window of working thresholds. Record the spread of the
  ten homed positions per axis: the expectation (to be measured, not a
  design guarantee) is under one full step, 0.2 mm at 40 mm / 200 steps;
  StallGuard reports a stall within up to four full steps of rotor lag
  (datasheet 11.3), so up to about 0.8 mm is possible in principle, and a
  wide spread means the stall is detected at varying load. Record the
  window, the final value, the spread, the motor type and temperature.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
