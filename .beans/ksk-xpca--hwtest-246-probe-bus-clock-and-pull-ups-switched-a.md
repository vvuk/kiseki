---
# ksk-xpca
title: "hwtest 246: Probe bus clock and pull-ups switched at run time (ksk-i5di) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 246 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 246" or "#246" mean this bean).

Implementation: ksk-i5di

- **Energised:** nothing moves (probe readings only); the Eddy USB on the Ender 3's toolhead
  (or on its own cable). The EXP1 coil-board setup is scrapped (hwtests
  090, 091, 190, 195), so there is no SKR-header probe bus to test.
- [ ] **Closes:** the device applies `bus_mode` at run time (user decision
  2026-12-02): one image reads the probe at 100 kHz with the MCU's internal
  pull-ups and at 400 kHz with them off, switching on a reconfiguration,
  on the STM32 (`fw/kiseki-fw-stm32/src/i2c_bus.rs`) and the RP2040
  (`fw/kiseki-fw-rp/src/ldc1612.rs`). Tested on the host (mock bus,
  `ldc1612_task_tests.rs`) and the simulator only.
- **Prerequisites:** the images flashed (the user or the bench agent):
  `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main
  --flash` (only if the SKR is not already on this build) and `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl
  --device eddy --flash` (check each with `--print` first). Both change
  their build hash with this branch (the Eddy USB board file changed; see 245).
  The Eddy USB bench config (`ender3-skr-mini-eddy.kdl`) now runs the
  board at 400 kHz with external pull-ups (it ran 100 kHz/internal on
  `main` through its build options); the config summary line shows it.
- **Do (Eddy USB):** the bench config as is (board bus, 400 kHz, pull-ups
  off), the same way (daemon on `configs/printers/ender3-skr-mini-eddy.kdl`,
  `kiseki-cli eddy status` once a second): chip ids and 60 s of readings;
  then add `i2c-bus "ldc" from="eddy:LDC-I2C" { speed-khz 100;
  internal-pull-ups #true; }`, `kiseki-cli reload` and repeat without
  reflashing; then remove it again and `kiseki-cli reload`.
- **Expected:** every run reads chip ids 0x5449 0x3055 and steady readings,
  no reflash between runs, and the same build hash reported each time.
  Eddy USB (external pull-ups, #217): both modes read. Analyser: SCL near 100 and
  400 kHz respectively; at 400 kHz/off on the Eddy USB the rise time is the
  external pull-ups' alone. The STM32 half of the switch (`i2c_bus.rs`) has
  no hardware setup left to run on; it stays host and simulator tested.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
