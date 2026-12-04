---
# ksk-4z1q
title: "hwtest 056: Runaway check by detaching the sensor at low temperature"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 56 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 56" or "#56" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** ksk-ps5w (runaway rules).
- **Needs:** 55. The hotend thermistor can be pulled out of its block
  (most Ender hotends: a screw clamp).
- **Do:** with the printer cold, pull the thermistor out of the block
  (leave it wired, in air), start the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl` and from a second terminal
  `kiseki-cli gcode 'M104 S120'`; watch `kiseki-cli temps` and
  `kiseki-cli log`.
- **Expected:** "not heating" host fault after about 20 s (the reading
  does not rise 2 °C at full power), heater off; with the host rule
  disabled for the test (`runaway { heating-window 600 }` in a copy of the
  config) the device's own rule faults `HeatingStalled` at 30 s
  (`device-window`). The block must not exceed about 150 °C during the
  test (stop it with the switch otherwise).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
