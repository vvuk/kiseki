---
# ksk-ezxt
title: "hwtest 060: Heater-linked fan and panic state"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-4z4l
---

Hardware test 60 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 60" or "#60" mean this bean).

Implementation: ksk-ps5w

**Image:** the heat-sink fan part runs the config's image (`cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main`). The `panic-test` and `watchdog-test` images are built from the same config with `--features panic-test` / `--features watchdog-test`; cargo features are part of the build hash, so a config refuses them unless `kiseki-printer` is given `--allow-firmware-mismatch` (Common setup), which is how these runs go.

- [ ] **Closes:** ksk-ps5w (fans, panic).
- **Do:** with the daemon `kiseki-printer --config
  configs/printers/ender3-skr-mini-test-fixture.kdl` (plus `--allow-firmware-mismatch`
  on the test images) running, heat the hotend to 60 °C (`kiseki-cli
  gcode 'M104 S60'`), then target 0 (`kiseki-cli gcode 'M104 S0'`) and watch the
  heat-sink fan; flash a `panic-test` build and enable a heater before the
  panic (fw README) and check the heater LED.
- **Expected:** the heat-sink fan runs while the hotend is above 50 °C,
  whatever is commanded, and stops below; after the panic every heater
  and fan output is inactive (LEDs dark). Repeat with the
  `watchdog-test` image (#44, built with `--config-node 'firmware { watchdog #true }'`; without the
  IWDG the image refuses to heat) while a heater holds 60 °C: through the IWDG
  reset and after it the heater LED stays dark (pins inactive from init,
  heater unconfigured).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
