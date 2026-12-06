---
# ksk-g8rl
title: 'hwtest 281: STALLGUARD_TUNE on the Ender''s shared driver UART'
status: todo
type: task
created_at: 2026-12-06T20:52:42Z
updated_at: 2026-12-06T20:52:42Z
parent: ksk-2l99
---

Implementation: ksk-udp4

**Image:** the config's image: `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` (the SKR Mini E3 V3.0; Common setup). Flash it first if the board runs an older image.

- [ ] **Closes:** `STALLGUARD_TUNE` on a real TMC2209 on a shared driver UART (the SKR's soldered drivers): SG_RESULT (0x41) and TSTEP (0x12) read during a move at the homing speed, readings inside 0..510 that change with speed and current (the datasheet says both influence SG_RESULT, 11.2 and 11.4, p. 59, without a direction; note what they do), the suggested `threshold` works for sensorless homing, and the drivers are back at their config afterwards. The Trident (hwtest 138) cannot use the helper: its modules sit on socket lines, which refuse reads during motion (bean ksk-exc3).
- **Setup:** the Ender 3 with a copy of `configs/printers/ender3-skr-mini-eddy.kdl` changed for sensorless X: the board's X-DIAG jumper fitted and stated (`jumper "X-DIAG" on`), X's `endstop` line `endstop stall="stepper-x" threshold=1` (nearly never fires, so it will not stop the move at the end either: the head must be placed by hand and the explicit `DISTANCE` kept well inside the free travel; readings taken while the motor grinds at an end would not be valid), X `homing` single approach (no `second-speed`). The X switch may stay mounted. Head by hand in the middle of X, hand on the power switch.
- **Do:**
  0. Daemon running with the copy, `kiseki-cli enable`, X unhomed, console: `STALLGUARD_TUNE AXIS=X` (no `DISTANCE`). Expected: refused at once ("X is not homed ... place the carriage by hand ... DISTANCE"), nothing moves, no driver register written (an unhomed axis has no default distance; bean ksk-9xpa).
  1. Console: `STALLGUARD_TUNE AXIS=X DISTANCE=60` (moves +60 mm from the middle; well short of the end). Expected: the reply lists 50 or more samples at speed, min/max/mean inside 0..510 with a spread of a few percent, `below speed` reads (acceleration), a suggested threshold; no `DIAG fired` line and no `skipped: the driver bus answered slowly` line. Note `below speed` against the move's acceleration and braking time (TSTEP is held at its last interval for up to about 87 ms after the last step, Rev. 1.09 p. 28, and burst step output could make it jitter): a count far above the time spent off cruise speed / 10 ms means TSTEP pushes cruise readings out.
  2. Same with `DISTANCE=-60` (back): similar readings. Note min, mean, suggestion of both directions.
  3. Current: add ` current=0.4` to the `endstop stall=` line, reload, step 1 again: the readings change (Rev. 1.09 11.4, p. 59); note how. Then `kiseki-device driver status X` after the daemon stops (or `driver read X chopconf`): the run-current setting is back (CS_ACTUAL and CHOPCONF.vsense as read before the run, at the config's run current).
  4. Speed: change X `homing speed` to 40, then 75 (75 % and 150 % of 50); step 1 for each; note the readings (the simulator's model rises with speed; the real motor is what counts).
  5. Use the suggestion: set `threshold=` to the step-1 suggestion, reload, `G28 X` five times: each stops on contact at the min end, no false stall in the acceleration (no "stall reported ... before the move reached its speed" error), a short soft stop. Note the spread of the reference (M114 after `G28 X` then `G1 X50`; the head position by eye or a gauge).
  6. A stall during tuning: head 30 mm from X min, threshold back at the suggestion, `STALLGUARD_TUNE AXIS=X DISTANCE=-60`: the move stops at the end with the `DIAG fired` line and no suggestion.
  7. Abort: `STALLGUARD_TUNE AXIS=X DISTANCE=150` from X 20 and `kiseki-cli halt` mid-move; `kiseki-cli recover`, `kiseki-cli enable`; step 3's driver read: settings restored.
- **Expected:** as in each step; no driver error in `driver status`; the axis unhomed after every run (M114 shows `not homed: X`).

Not run.
