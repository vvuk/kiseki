---
# ksk-kd6v
title: 'hwtest 138: Sensorless homing: SGTHRS tuning on the Trident'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T20:52:51Z
parent: ksk-2l99
blocked_by:
    - ksk-5bzs
---

Hardware test 138 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 138" or "#138" mean this bean).

Implementation: ksk-mted (sensorless homing), ksk-9dz8 (homing current)

- [ ] **Closes:** the `threshold=100 current=0.4` VERIFY of the Trident
  example (X and Y), its 40 mm/s homing speed; TCOOLTHRS at half the
  homing speed.
- **Tune at the homing current** (ksk-9dz8): the motor current changes the
  StallGuard reading (TMC2209 datasheet Rev. 1.09, 11.4, p. 59), so tune
  with `current=0.4` on the `endstop stall=` lines as committed, and
  change neither current nor speed after tuning (a different `current=`
  needs a new tuning). Both belt motors home at 0.4 A and return to
  `run-current` 0.85 A afterwards (hwtest 275 checks that on the chips).
- **Equipment:** the Trident, head in the middle, hand on the power switch.
  Start from the owner's value, `threshold=100` at 0.4 A (their previous
  setup's pair), not from a low value; if the first homing at 100 does not
  stop on contact, lower it (less sensitive) only after checking DIAG
  (hwtest 137).
- **Knock check:** at 0.4 A the stop at the end should be a short soft
  contact, not a loud knock; a loud knock with a correct stop means the
  stall is detected late (threshold too low for this current): raise it.
- **Do:** the daemon `kiseki-printer --config
  configs/printers/trident-manta-ebb36.kdl` running, from a second
  terminal `kiseki-cli enable` and `kiseki-cli home x` (after each
  `threshold` edit `kiseki-cli reload`, which brings the session up again
  with the motors released, then `kiseki-cli enable`); starting from 100,
  find the lowest value that stops X at the end on the first contact
  without a loud knock (steps of 10 down from 100 until it fails to stop,
  then back up); note the value; then raise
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



## Result 2026-12-06 (bench agent, main 1cba015b, deployed images Manta a01fda16e08d4444 / EBB36 1c5d dff0651322b01d1d, no reflash): NOT RUN, blocked

`kiseki-cli enable` was refused twice, before any motor was energised: `device main: clock model too poor (1.04 ms / 1.11 ms after 3 re-syncs, limit 350µs)`. Bug ksk-23tv. No motion, no homing, no driver reading with the motors enabled. Raw data: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-138.md.
Text note: the line "if the first homing at 100 does not stop on contact, lower it (less sensitive)" contradicts docs/tmc2209.md (stall when SG_RESULT <= 2 x SGTHRS, higher = more sensitive) and this bean's own knock check. A missed stall needs a HIGHER threshold; a stop mid-travel needs a lower one.


Note (ksk-udp4): the `STALLGUARD_TUNE` helper cannot be used here: the Trident's A/B drivers are socket modules, whose lines refuse register reads during motion (bean ksk-exc3); it is refused with that message. Tune by the procedure above; the helper's own hardware test is hwtest 281 on the Ender.
