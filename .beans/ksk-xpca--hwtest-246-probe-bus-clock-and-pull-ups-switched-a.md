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

- **Energised:** nothing moves (probe readings only); the SKR in the Ender 3
  with the coil board on EXP1.8/EXP1.6; separately the Eddy USB on its own
  cable.
- [ ] **Closes:** the device applies `bus_mode` at run time (user decision
  2026-12-02): one image reads the probe at 100 kHz with the MCU's internal
  pull-ups and at 400 kHz with them off, switching on a reconfiguration,
  on the STM32 (`fw/kiseki-fw-stm32/src/i2c_bus.rs`) and the RP2040
  (`fw/kiseki-fw-rp/src/ldc1612.rs`). Tested on the host (mock bus,
  `ldc1612_task_tests.rs`) and the simulator only.
- **Prerequisites:** the images flashed (the user or the bench agent):
  `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main
  --flash` and `cargo build-fw configs/printers/ender3-eddy-usb-hwtest.kdl
  --device eddy --flash` (check each with `--print` first). Both change
  their build hash with this branch (the Eddy USB board file changed; see 245).
  The Eddy USB bench config (`ender3-eddy-usb-hwtest.kdl`) now runs the
  board at 400 kHz with external pull-ups (it ran 100 kHz/internal on
  `main` through its build options); the config summary line shows it.
- **Do (SKR):** with the config as it is (`speed-khz 100; internal-pull-ups
  #true`), start the daemon `kiseki-printer --config
  configs/printers/ender3-eddy-hwtest.kdl` (never enables) and from a
  second terminal `for i in $(seq 30); do kiseki-cli eddy status; sleep 1;
  done`: chip ids, 30 s of readings. Then edit the bus to
  `speed-khz 400; internal-pull-ups #false`, `kiseki-cli reload` (the
  changed config brings the session up again) and read again without
  reflashing; then back to 100/`#true` and `kiseki-cli reload`. With an
  analyser on SCL, measure the clock in each run. Stop the daemon with
  Ctrl-C at the end.
- **Do (Eddy USB):** the bench config as is (board bus, 400 kHz, pull-ups
  off), the same way (daemon on `configs/printers/ender3-eddy-usb-hwtest.kdl`,
  `kiseki-cli eddy status` once a second): chip ids and 60 s of readings;
  then add `i2c-bus "ldc" from="eddy:LDC-I2C" { speed-khz 100;
  internal-pull-ups #true; }`, `kiseki-cli reload` and repeat without
  reflashing; then remove it again and `kiseki-cli reload`.
- **Expected:** every run reads chip ids 0x5449 0x3055 and steady readings,
  no reflash between runs, and the same build hash reported each time.
  SKR coil board without pull-ups: 100 kHz with internal pull-ups works
  (as 195); 400 kHz with pull-ups off is expected to fail with a bus error
  (no pull-ups at all: lines low, `Bus`/`I2c` health in the stats) and must
  recover at 100 kHz on the next run without a power cycle. Eddy USB
  (external pull-ups, #217): both modes read. Analyser: SCL near 100 and
  400 kHz respectively; at 400 kHz/off on the Eddy USB the rise time is the
  external pull-ups' alone. On the SKR coil board with no pull-ups at all
  the boot log may carry one `SdaStuck`/`SclStuck` bus warning: the task
  clears the (floating) bus once before the host's first configuration;
  nothing is read or pushed meanwhile (not a fault).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
