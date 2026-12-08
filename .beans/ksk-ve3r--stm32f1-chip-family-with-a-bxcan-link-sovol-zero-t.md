---
# ksk-ve3r
title: STM32F1 chip family with a bxCAN link (Sovol Zero toolhead, STM32F103)
status: in-progress
type: feature
priority: normal
created_at: 2026-12-08T19:20:45Z
updated_at: 2026-12-08T20:56:34Z
---

New chip family for the Sovol Zero toolhead: STM32F103 (Cortex-M3, `thumbv7m-none-eabi`), 8 MHz crystal, 72 MHz, CAN on PB8/PB9 at 1 Mbit/s through bxCAN (not FDCAN), no USB in use (on the F103 USB and CAN share packet RAM and cannot run together).

Facts from the user's working stock setup (read 2026-12-08, not measured by us): Katapult bootloader (user, 2026-12-08) of 8 KiB, application at 0x0800_2000, flashed over CAN. The stock build is configured as "f103xe" with 64 KiB flash and 20 KiB RAM, which are conservative build defaults, not necessarily the part: read the exact part number (marking or ID registers) before sizing the image and choosing the build profile.

Needed:
- `ChipFamily::F1` in `kiseki-board` (target, build command, UID address, profile rule), chip RAM table for the Katapult request slot, embassy feature, `chip/f1.rs` behind the chip boundary (`chip/mod.rs`: clocks and the boot checks, early safe pins (F1 GPIO uses CRL/CRH, not MODER), IWDG, reset cause, thermistor ADC (12-bit), interrupt priority bits (4 on the F103), timer reservations).
- A bxCAN backend for the CAN link (frame format, filters, bit timing for bxCAN BRP/TS1/TS2, TX mailboxes vs FDCAN's FIFO, error and bus-off reporting) next to the FDCAN one. bxCAN also matters for an F4 family later (ksk-rm47).
- Thumbv7m: check fw-core and fw-support build and run there (no FPU, has hardware divide), tick-code guard (`check-tick-code.sh`).
- Later, for the Zero toolhead: I2C for the eddy probe (LDC1612 on I2C2) and SPI2 for its LIS2DW accelerometer (PB12..PB15); separate beans.

## Todo
- [ ] read the toolhead's exact part number (bench, with the user's OK)
- [ ] F1 family in kiseki-board and the firmware chip boundary
- [ ] bxCAN link backend
- [ ] Sovol Zero toolhead board file (configs/boards/)
- [ ] check block lines (fw README, AGENTS.md checks) and hwtest beans


## Recovery path (user, 2026-12-08)

The Sovol Zero toolhead board enters Katapult by double reset, and the ROM DFU by its boot button. Not yet checked on the bench.
