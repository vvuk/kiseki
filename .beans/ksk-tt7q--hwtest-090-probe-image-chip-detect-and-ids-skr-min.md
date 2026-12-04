---
# ksk-tt7q
title: 'hwtest 090: Probe image, chip detect and ids (SKR Mini E3 V3.0)'
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T01:46:56Z
parent: ksk-jnvq
---

Hardware test 90 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 90" or "#90" mean this bean).

Implementation: ksk-g84e

**Image:** the config's image, `cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** the STM32 LDC1612 driver's init (`fw/kiseki-fw-stm32/src/probe.rs`, ksk-g84e).
- **Do:** after 195. The user's wiring (section header): EXP1.8 (PA9,
  SCL), EXP1.6 (PA10, SDA), 5 V from EXP1 pin 1 (the coil board
  regulates), GND; build the image in the section header; check the
  defmt log lines `ldc1612 bus I2C1 (SCL PA9, SDA PA10)` and
  `ldc1612 bus: SCL 0x9 SDA 0xa at 100 kHz, internal pull-ups true`; start
  the daemon `kiseki-printer --config configs/printers/ender3-eddy-hwtest.kdl`
  and from a second terminal `kiseki-cli eddy status` (drivers off: neither
  enables); stop the daemon with Ctrl-C. (Other boards: EXP1.4/EXP1.5, 3.3 V from SPI1
  pin 7 unless the coil board has a regulator.)
- **Expected:** reply `Ok` with ids 0x5449 / 0x3055 and the log line
  `ldc1612: at 0x2a`; address 0x2B (ADDR low) gives `NoChip`; with
  the coil board unpowered `NoChip` or `Bus` within a few ms, USB and the
  status LED unaffected.
- **Also (merged former 90):** note whether the coil board has a CLKIN
  oscillator (the config's `reference-clock` is required; VERIFY its
  `hz=`); with SDA or the coil board unplugged configuration fails
  `NoChip`, Z homing refuses with that message, X/Y still work.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

## Reasons for Scrapping

The EXP1 bare-coil probe wiring and its config `ender3-eddy-hwtest.kdl` are gone (user decision 2026-12-03, ksk-67cr): the printer probes with the BTT Eddy USB (`configs/printers/ender3-skr-mini-eddy.kdl`). This test only makes sense for the coil on EXP1.8/EXP1.6.
