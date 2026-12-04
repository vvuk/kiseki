---
# ksk-2tg5
title: "hwtest 059: Calibration and the model controller"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 59 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 59" or "#59" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (model controller).
- **Do:** cold printer; terminal 1 the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl`; terminal 2 `kiseki-cli heater
  calibrate hotend 220 part` (about 4 min, live progress);
  copy the printed `control "model" { ... }` into the hotend heater,
  `kiseki-cli reload` (the daemon takes the changed config), then
  `kiseki-cli console` with the lines `M104 S210`, `M109 S210`, `sleep
  120`, `SET_FAN FAN=part SPEED=1`, `sleep 120`, `temps`. Stop the daemon
  (Ctrl-C: heaters off) at the end.
- **Expected:** calibration ends with gain, time constant, dead time and
  fan loss of plausible size (gain 400-900 °C, time constant 100-400 s,
  dead time 1-10 s); with the model controller the overshoot is below 2 °C
  and the hold within ± 1 °C; switching the part fan on dips less than
  2 °C. Record the numbers here.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
