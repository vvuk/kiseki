---
# ksk-ve3r
title: STM32F1 chip family with a bxCAN link (Sovol Zero toolhead, STM32F103)
status: completed
type: feature
priority: normal
created_at: 2026-12-08T19:20:45Z
updated_at: 2026-12-09T01:35:31Z
---

New chip family for the Sovol Zero toolhead: STM32F103 (Cortex-M3, `thumbv7m-none-eabi`), 8 MHz crystal, 72 MHz, CAN on PB8/PB9 at 1 Mbit/s through bxCAN (not FDCAN), USB link: follow-up ksk-pirk (exclusive with CAN: on the F103 USB and CAN share packet RAM).

Facts from the user's working stock setup (read 2026-12-08, not measured by us): Katapult bootloader (user, 2026-12-08) of 8 KiB, application at 0x0800_2000, flashed over CAN. The stock build is configured as "f103xe" with 64 KiB flash and 20 KiB RAM, which are conservative build defaults, not necessarily the part: read the exact part number (marking or ID registers) before sizing the image and choosing the build profile.

Needed:
- `ChipFamily::F1` in `kiseki-board` (target, build command, UID address, profile rule), chip RAM table for the Katapult request slot, embassy feature, `chip/f1.rs` behind the chip boundary (`chip/mod.rs`: clocks and the boot checks, early safe pins (F1 GPIO uses CRL/CRH, not MODER), IWDG, reset cause, thermistor ADC (12-bit), interrupt priority bits (4 on the F103), timer reservations).
- A bxCAN backend for the CAN link (frame format, filters, bit timing for bxCAN BRP/TS1/TS2, TX mailboxes vs FDCAN's FIFO, error and bus-off reporting) next to the FDCAN one. bxCAN also matters for an F4 family later (ksk-rm47).
- Thumbv7m: check fw-core and fw-support build and run there (no FPU, has hardware divide), tick-code guard (`check-tick-code.sh`).
- Later, for the Zero toolhead: I2C for the eddy probe (LDC1612 on I2C2) and SPI2 for its LIS2DW accelerometer (PB12..PB15); separate beans.

## Todo
- [x] (moved to hwtest 333) read the toolhead's exact part number (bench, with the user's OK): now hwtest 333 (ksk-1r0z). The part is assumed an STM32F103xE (512 KiB flash, 64 KiB RAM; user decision 2026-12-08); if the read shows a smaller part, the sizing is revisited
- [x] F1 family in kiseki-board and the firmware chip boundary
- [x] bxCAN link backend
- [x] Sovol Zero toolhead board file (configs/boards/)
- [x] check block lines (fw README, AGENTS.md checks) and hwtest beans

## Recovery path (user, 2026-12-08)

The Sovol Zero toolhead board enters Katapult by double reset, and the ROM DFU by its boot button. Not yet checked on the bench.

## Hardware tests

Epic ksk-klkn (hwtest: Sovol Zero toolhead): hwtest 333 part number and sizing (ksk-1r0z), 334 boot and clocks, device tick, priorities (ksk-1y6p), 335 CAN at 1 Mbit/s and Katapult over CAN (ksk-z2yb), 336 thermistor ADC and CAN nonce (ksk-450d), 337 IWDG and reset cause (ksk-xjov), 338 safe pins (ksk-pawe).

## Follow-ups

- ksk-fxtx: the board file's remaining pins (needs the user's stock printer config or a vendor document).
- ksk-hyb4: F1 hardware PWM (AFIO remap) and the TMC driver UART.
- ksk-6afm: F1 I2C for the LDC1612 eddy probe; ksk-iwoq: F1 SPI2 and a LIS2DW driver.
- ksk-pirk: F1 USB link (exclusive with CAN).

## Summary of Changes

Built on the simulator-free path only (firmware builds, host tests); nothing has run on hardware.

- `kiseki-board`: `ChipFamily::F1` (STM32F103*: crate kiseki-fw-stm32, target thumbv7m-none-eabi, `cargo build-f1`, UID 0x1FFF_F7E8), build row STM32F103C8 / feature `stm32f103c8` / `ProfileRule::SizeZ` (`release-z`).
- `kiseki-fw-support`: `Family::F1` (20 KiB RAM, ports A..E, reserved TIM2/TIM3 (device tick) and TIM4 (time driver)), the F103 ADC channel table, `can_timing::nominal_bxcan` (bxCAN field limits, sample point closest to the target: 1 Mbit/s from 36 MHz = prescaler 3, 1+8+3, 75 %), the bxCAN interrupt names.
- `kiseki-fw-stm32`: `chip/f1.rs` (72 MHz from the crystal, bounded HSE start and a 64 MHz HSI fallback tree, the device tick from TIM2 cascaded into TIM3, CRL/CRH pin modes, IWDG /8 from the 30..60 kHz LSI, reset cause, register-level ADC1, 4 priority bits); pin modes moved behind the chip boundary (`chip::pin_output` and friends); the CAN link split into a controller-independent `can_link.rs` and backends `can_link/fdcan.rs` (G0, unchanged behaviour) and `can_link/bxcan.rs` (embassy's bxCAN driver for bring-up, filters by register, one mailbox in flight with TXOK polled, FOVR and ESR); F1 CAN nonce without the LSI source; build.rs F1 arms (crystal required, no USB link, software PWM only, F1 at opt-level z); profile `release-z`; aliases build-f1/clippy-f1/run-f1; `check-tick-code.sh` F1 list.
- `configs/boards/sovol-zero-toolhead.board.kdl`: CAN link, crystal, Katapult at 0x2000, STM32F103C8 64 KiB (unverified part); no other pins (not known).
- `kiseki-config`: F1 arms refusing the eddy probe and the accelerometer. `kiseki-fwbuild` tests: a board without `led` is planned with a status pin.
- Docs: fw/README.md (Sovol Zero toolhead section, build lines, size budget), docs/dev/05 and 11, docs/dev/12-status.md, docs/hardware-test-queue.md, docs/decisions.md (user decision 2026-12-08: F1 at opt-level z, 95 % budget, 64 KiB until the part is read; unsafe register row), AGENTS.md check blocks. Reference PDFs RM0008 Rev 21 and DS5319 Rev 20 saved in ~/proj/kiseki-docs/.


## Fix round (review of 2026-12-08)

- DLC 9..15 no longer panics the bxCAN receive path: the payload is taken through `kiseki_fw_support::can_rx::classic_payload` (host tests), never embassy's `Frame::data()`.
- JTAG released, SWD kept: AFIO_MAPR.SWJ_CFG = 010 before the early safe levels (`chip::release_jtag_pins`) and embassy's `Config::swj = SwdOnly`; PA15/PB3/PB4 usable; build.rs refuses any use of PA13/PA14 (`kiseki_fw_support::tables::f1_swd_pin_users`, host tests).
- Re-sized for the assumed STM32F103xE (user decision 2026-12-08): build row STM32F103RE / `stm32f103re`, 512 KiB, RAM 64 KiB with the Katapult request slot at 0x2000_4FF8 (Katapult's F103 RAM_SIZE is 20 KiB on every F103) and the image's RAM above it (`boot::katapult_layout`, host tests); opt-level 2, standard 85 % budget, logging on by default; `release-z` and `ProfileRule::SizeZ` removed. CAN-only image 90 276 B with logging (17.5 % of 504 KiB), 74 856 B without.
- bxCAN FIFO overruns latched in the RX interrupts before embassy's drain clears FOVR (`FovrLatch`, bound first in `CanIrqs`); `can-overrun-test` feature for hwtest 335.
- F1 fallback tree: SysTick reload and the grid check's cycles per tick follow the real core clock (`chip::sysclk_hz`). A PLL a bootloader left running is stopped before the clock setup (`stop_pll`; a failure records BootCheck RCC_RESET but most likely ends in embassy's unbounded clock-setup waits: an IWDG reset loop, outputs safe).
- hwtests 334, 335, 338 extended (same clock through Katapult and SWD; no spurious faults on the fallback; DLC 9/15; overrun test; stuck bus at boot; flash past 0x0801_0000; JTAG pins).

## Landed

Landed on main 2026-12-08 (commits 4c81a8b4, 5366fbd8, 2b57a17d) after review, a fix round, a delta review and the landing gate. Only the hwtests under ksk-klkn (333-338) remain. Follow-ups: ksk-pirk (USB link, exclusive with CAN), ksk-nadl (F1 driver SPI pin checks), ksk-fxtx (toolhead pins), ksk-hyb4, ksk-6afm, ksk-iwoq.
