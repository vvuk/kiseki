---
# ksk-03vg
title: "hwtest 132: Trident: bring-up of the two-device example config"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ucrl
---

Hardware test 132 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 132" or "#132" mean this bean).

Implementation: ksk-ximf

**Image:** the config's image per device: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (one image per device) (Common setup).

- [x] **Closes:** `configs/printers/trident-manta-ebb36.kdl` on a real Trident (ksk-ximf).
- **Equipment:** Voron Trident with BTT Manta M8P V2.0 (STM32H723, USB to the
  CM5 host `bigfoot`, id `trident-manta`, TMC2209 modules in sockets M1..M5)
  and toolhead 0's EBB36 CAN V1.2 (id `trident-ebb36-1c5d`, chip suffix) on a
  USB-CAN adapter (`can0`, 1 Mbit/s); toolhead 1's EBB36 (`trident-ebb36-7572`)
  shares the bus and is not declared in the config; motor power on, heaters
  unplugged.
- **Do:** both device ids are in the config; `kiseki-printer --config ... check`,
  then the bring-up as a one-shot, `kiseki-printer --config ... exec M114`
  (brings both devices up once, exit 0, then shuts down; or start the
  daemon, `kiseki-cli status`, and stop it with Ctrl-C). With no
  `kiseki-printer` running (it owns the devices), one device at a time:
  `kiseki-device --serial <manta tty> driver read <M1..M5> <reg>`, and
  `kiseki-device --can can0 --id trident-ebb36-1c5d driver read <E> <reg>` (single-device
  commands; `kiseki-device` with no command prints its usage).
- **Expected:** both devices found; five socket TMC2209s (M1..M5) attach and verify;
  the EBB36 TMC2209 answers; no config errors.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.

**Result 2026-12-05 (bench agent): PASS.** Main 9d7d50ee (deploy omrmykxo-8fd5fa71-dirty, bean edits only); images: main a01fda16e08d4444 (already on the Manta, matches `--print`), tool dff0651322b01d1d (already on toolhead 0, matches); no reflash. `check` exit 0 (one warning: beta-only hotend model). `exec M114` exit 0 in 0.78 s, both devices bound, no fault (motion thread real-time priority refused, EPERM: note). Daemon: `status` configured, both connected, clocks +2.3 / +18.0 ppm; cold readings bed TB 21.4 °C, hotend TH0 19.7 °C; SIGINT exit within 0.25 s, clean log. Driver reads with no daemon (Manta motors 0..4 = M1..M5, EBB36 motor 0): VERSION 0x21 on all six, GCONF 0x1c4 (SpreadCycle), CHOPCONF A/B 0x01010005 (128 usteps, no interpolation), Z 0x12030005 (64), E 0x14030005 (16), IHOLD_IRUN reads 0 (write-only register), DRV_STATUS 0x8006/0x8008/0x800a0000: standstill, no ot/otpw/s2g/s2vs/ol, GSTAT 0. Open for hwtest 133: `endstops` shows the Z probe (tool:ENDSTOP-PB6, trigger high) TRIGGERED at rest. Raw: `~/proj/kiseki-docs/bench-results/RESULTS-hwtest-132.md`.

## Summary of Changes

First `kiseki-printer` bring-up of the Trident (Manta M8P V2.0 + toolhead 0 EBB36) passed: check, one-shot `exec M114`, daemon status/temps/endstops and SIGINT shutdown, and register reads of all six TMC2209s matching the config. Bean texts of hwtests 132-136 corrected from Octopus V1.1 to the Manta M8P V2.0 (sockets M1..M5, ids `trident-manta` and `trident-ebb36-1c5d`, toolhead 1 not declared, sensorless X/Y on M1/M2-DIAG, bed SSR on HE0).
