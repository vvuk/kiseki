---
# ksk-s0br
title: "hwtest 181: LED on a switched output (ksk-qlgv part 1)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 181 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 181" or "#181" mean this bean).

Implementation: ksk-qlgv

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

Host-side role on a fan output; nothing new in the firmware. Needs an LED
strip (or a meter/analyser) on a free fan output and

```kdl
led "case" output="main:FAN2" { default 0.25; }
```

- [ ] Reset the board with the host not running: the LED is off.
- [ ] The daemon `kiseki-printer --config configs/printers/<x>.kdl` (commands below through `kiseki-cli` or `kiseki-cli console`): after bring-up the
  LED is at 25 % (analyser: 25 % duty at the output's PWM frequency;
  SKR FAN2 is hardware PWM on TIM15_CH2, 100 Hz unless `pwm-hz` says
  otherwise). Visible flicker at 100 Hz: note it, and try `pwm-hz=1000`
  in the board file.
- [ ] `SET_LED LED=case BRIGHTNESS=1`, `SET_LED LED=case BRIGHTNESS=0`, `SET_LED BRIGHTNESS=0.5`: the
  output follows (100 %, off, 50 %).
- [ ] With the LED on: raise a machine fault (unplug the hotend
  thermistor of a configured, powered heater, or press Ctrl-C in
  `kiseki-cli console` during a `G1` move, which aborts it: the machine
  faults and keeps the drivers until the config's
  `faulted-release-timeout`, default 600 s), then kill the host (`kill -KILL` the
  daemon): the LED stays on in both; `SET_LED LED=case BRIGHTNESS=0`
  after the thermistor fault still works
  while the host is alive; reset the board: off.
- [ ] A config with `led` on `main:FAN4` (Octopus) or `max-power 0` is
  refused by `kiseki-printer --config ... check` with a message.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
