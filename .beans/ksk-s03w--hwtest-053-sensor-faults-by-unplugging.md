---
# ksk-s03w
title: "hwtest 053: Sensor faults by unplugging"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
blocked_by:
    - ksk-q212
---

Hardware test 53 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 53" or "#53" mean this bean).

Implementation: ksk-ps5w

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** not done (the user declined unplugging; it also needs heat).

- [ ] **Closes:** ksk-ps5w (range rules).
- **Needs:** 51, 52; heaters connected; printer cold.
- **Do:** start the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl`; from a second terminal
  `kiseki-cli gcode 'M104 S60'`, after 10 s `kiseki-cli temps`, then pull
  the TH0 plug while it heats; recover (`kiseki-cli recover`), plug it
  back. Repeat shorting the TH0 pins with a jumper wire (sensor short) at
  a 60 °C target.
- **Expected:** within 0.5 s of the unplug the machine faults with
  `SensorRange` (or `SensorJump` when the edge fell mid-report) on
  `Heater(1)`, the HE0 LED goes dark and stays dark; `recover` clears it
  only with the sensor back in place (else it faults again within 0.25
  s). The bed is turned off too (every heater off on any fault).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
