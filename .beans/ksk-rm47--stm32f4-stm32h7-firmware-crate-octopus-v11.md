---
# ksk-rm47
title: STM32F4 / STM32H7 firmware crate (Octopus V1.1)
status: todo
type: task
priority: normal
created_at: 2026-11-27T23:59:13Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

Firmware only exists for the STM32G0 (fw/kiseki-fw-stm32). The Octopus V1.1 needs an F4 build (F446/F429/F407: bxCAN, OTG_FS USB, 12 MHz HSE, SD bootloader at +32 KiB) and, for the user's board, an H7 build (H723: FDCAN in classic mode, OTG_HS with internal FS PHY, 16-bit ADC, bootloader at +128 KiB, D-cache/MPU policy). Board files: boards/btt-octopus-v1.1-*.board.kdl. build.rs chip_ram needs the RAM layout of each chip.

Variant structure (DECIDED by the user 2026-11-27): one thin variant file per exact chip; the F4 variants differ in flash (F446ZE/F407ZE 512 KiB, F429ZG 1 MiB). Board hash: the variant's `mcu` node is part of the hash, so each variant has its own hash and a firmware built for one chip refuses to run against another variant's host config, as intended.

Hardware tests owed (add to docs/hardware-test-queue.md when built):
- H723: crystal Y1 marking and clock tree at 550 MHz; FDCAN1 on PD0/PD1 through the MCP2542 at 1 Mbit/s classic CAN (alternate-function number also still to be checked in the datasheet); USB OTG_HS with the internal FS PHY on PA11/PA12; 16-bit ADC thermistor readings (PF3..PF7 channels); bootloader offset 0x20000 boots.
- F4: bxCAN CAN1 on PD0/PD1, OTG_FS enumeration, 12-bit ADC, SD bootloader +32 KiB.
- Each: heater/fan gate polarity (active-high), PA13/PA14 shared SWD pins, MOTOR3 enable level at reset (test #74).

## Progress (H7 branch, 2026-11-28)

- [x] Restructure: one crate, chip boundary `fw/kiseki-fw-stm32/src/chip/` (mod.rs lists the items; g0.rs, h7.rs), family from the board's mcu (`kiseki_fw_support::chip::Family`), `cfg(chip_family)`, one build command per family (`cargo build --release` G0, alias `cargo build-h7`), build.rs checks target + feature and names the command. G0 images unchanged in runtime behaviour (text +72..+120 B from codegen). G0 build-time policy did change: a G0 board with STEP pins on several ports, or with more than 4 heaters/fans/thermistors, used to be refused at build time and now builds with parked motors or held-off outputs and a warning (no board in the repo is affected).
- [x] H723 USB image: 400 MHz PLL1/VOS1/LDO, I-cache on, D-cache off, AXI SRAM, Katapult at 0x08020000 + slot 0x2401FFF8, crystal check vs HSI, OTG_HS FS PHY on PA11/PA12 (HSI48+CRS), ADC3 thermistors by register (12 bit), IWDG1, RCC_RSR reset cause, safe pins first (5 heaters, 6 fans, 8 ENABLE/STEP).
- [x] Motors parked on multi-port STEP boards (0 motors) until ksk-kv0j.
- [x] Hardware tests 106-115 (Octopus H723 first power-up).
- [x] Review fix round (2026-11-27): ADC3 conversions through `kiseki_fw_support::adc_seq` (flags cleared before each start, channel read back, bounded EOC, timeout = ADSTP + discard, OVR discarded, 16 failures = out of service; host tests: no channel shift after a timeout); G0 ADC checked (embassy clears EOC/EOS and stops first: no shift; unbounded wait fails safe); crystal check before the PLL (LPTIM1 on HSE vs TIM2 on HSI, every wrong crystal refused; post-init check kept), 10 % window; bounded USB33RDY check with refusal; TIM2 clock checked at boot (both families); reset cause `pin` only alone on the H7; LDO evidence from ST's CMSIS header; unverified-facts list in decisions; tests 106-115 reordered (IWDG before loads, VDD33USB, debug-halt freeze, levels in refuse/reset-loop states, Katapult startup GPIOs empty); Katapult FLASH_SIZE 256 KiB note; host hint for 0 motors.
- [x] Delta-review round (2026-11-27): clock tree normalised before the pre-PLL crystal check (`kiseki_fw_support::rcc_reset`: flash latency max, HSI on, SYSCLK = HSI, HSIDIV 1, prescalers / 1, PLLs off, HSE off then on with HSEBYP 0; bounded waits, failed step = refusal; skip path removed; 6 host tests); LPTIM ARROK cleared before each ARR write; ADC3 CR read-modify-write keeping non-action bits; docs: double-tap reset to reflash a refusing board, connect-under-reset over SWD, test 106 reads IWDG1_SW, test 113 unplugged-thermistor step, 10 % tolerance note. Noted, no action: adc.rs seq wraps at 65 535 periods (fresh-looking only long after the stale rule latched).
- [ ] Hardware bring-up of the H723 (tests 106-115).
- [ ] H723 CAN: ksk-no9u. Probe bus: ksk-19g5. >4 heaters/fans/thermistors: ksk-fqp8. Faster tick/D-cache: ksk-v2wx.
- [ ] F4 family (F446/F407/F429).

## What the F4 family still needs

- `kiseki_fw_support::chip`: `Family::F4` (STM32F446/F407/F429 chip names), target `thumbv7em-none-eabihf` (Cortex-M4F), RAM (F446: 128 KiB SRAM at 0x2000_0000; F407: 112+16 KiB SRAM1/2 at 0x2000_0000 contiguous 128 KiB, plus 64 KiB CCM not DMA-reachable; F429: 192 KiB at 0x2000_0000 with 64 KiB CCM separate: check each RM and Katapult's Kconfig RAM_START/RAM_SIZE for the request slot), ports A..I.
- Cargo features `stm32f446ze`, `stm32f407ze`, `stm32f429zg` and an alias `build-f4` (the feature differs per chip: one alias per chip, or `cargo build-f4 --features stm32f407ze`).
- `src/chip/f4.rs`: RCC (embassy rcc f247: HSE 12 MHz, PLL to 168 MHz (F407) / 180 MHz (F446/F429), PLL48CLK = 48 MHz for USB from PLLQ (no HSI48 on the F4: USB clock must come from the crystal), APB1 timer clock a multiple of 8 MHz for TIM2), GPIO clocks (RCC.AHB1ENR), IWDG (F4 IWDG v1 key/pr/rlr; DBGMCU.APB1FZ), reset cause (RCC.CSR: PORRSTF/BORRSTF/PINRSTF/SFTRSTF/IWDGRSTF/WWDGRSTF/LPWRRSTF, RMVF), USB = OTG_FS on PA11/PA12 (`usb::Driver::new_fs`, interrupt OTG_FS), ADC: 12-bit ADC1..3, embassy adc v2 driver (PF3..PF10 are ADC3 inputs on the F4; check channel numbers), no caches to configure (ART accelerator: embassy sets flash latency).
- CAN on F4 is bxCAN (CAN1 on PD0/PD1), not FDCAN: a different can_link backend (embassy `can::Can` bxCAN), timing calculator for bxCAN (BRP/TS1/TS2), Katapult CAN support (doc says F-series supported).
- Crystal check: F4 has no LPTIM; use TIM5/TIM11 input capture of the LSI or HSE/HSI via MCO, or the RTC; or skip and rely on clock sync.
- Safe pins first on F4: same PAC sequence (MODER + BSRR), ports A..G.



## Status note (stale-beans audit 2026-11-30)

H723 firmware is built (USB, clock sync, thermal, inputs, motors on multi-port STEP, socket TMC2209 UART, review rounds done); its hardware bring-up is queued as #106-#115 (power-up), #116-#121 (steps) and #122-#131 (socket lines), none run yet. Remaining code work: the F4 family (F446/F407/F429; see the section 'What the F4 family still needs' above) is not started; H723 follow-ups are ksk-no9u, ksk-19g5, ksk-fqp8, ksk-v2wx. Not being worked on.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 106 (ksk-ajdm, todo)
- hwtest 107 (ksk-5hfj, todo)
- hwtest 108 (ksk-3rb3, todo)
- hwtest 109 (ksk-4ww1, todo)
- hwtest 110 (ksk-wbzh, todo)
- hwtest 111 (ksk-34mw, todo)
- hwtest 112 (ksk-de42, todo)
- hwtest 113 (ksk-hjdi, todo)
- hwtest 114 (ksk-z43u, todo)
- hwtest 115 (ksk-p2n0, todo)
