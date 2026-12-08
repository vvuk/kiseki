---
# ksk-dobv
title: STM32H750 support (Sovol Zero main board)
status: completed
type: feature
priority: normal
created_at: 2026-12-08T19:20:45Z
updated_at: 2026-12-08T20:02:33Z
---

Main board of the Sovol Zero: STM32H750 (VB class), 25 MHz crystal, run at 400 MHz by the stock firmware. Add it as a second H7 part next to the H723 (`chip/h7.rs`, `kiseki_board::build_target`, chip RAM table, embassy feature, board-file `mcu`).

Facts from the user's working stock setup (read 2026-12-08, not measured by us):
- Katapult bootloader (user, 2026-12-08) in the first 128 KiB; the application starts at 0x0802_0000.
- The datasheet gives the H750 128 KiB of internal flash, so the application runs from flash the datasheet does not document (widely reported to be there on these parts). Our H7 image is about 140 KB. Before relying on it, read the real flash size on the board (flash size register / probe-rs) and decide `flash-kib` and the size budget from that. If the extra flash is not there, the image must fit elsewhere (the hard question of this bean).
- The stock firmware uses 128 KiB of RAM at 0x2000_0000 (DTCM); the H750 RAM map differs from the H723 (AXI SRAM size, SRAM1-4): check against the reference manual (RM0433) for the DMA-reachable buffers.
- USB on PA11/PA12 (OTG FS on this part, not OTG_HS with internal PHY as on the H723: check).
- ADC differences against the H723 (RM0433 vs RM0468): thermistor reading path in `chip/h7/adc1.rs`.
- Clock tree at 400 MHz (VOS1, not the H723's 550 MHz): `SYSCLK_HZ`, TIM2 clock, motion tick, the step-rate estimate.

On the Zero this board is also the host's USB-to-CAN bridge (ksk-pg52) and needs CAN on the H7 (H7 CAN bean). Hardware tests (hwtest beans when built): crystal and clock tree, real flash size, Katapult boots the image at +128 KiB, USB enumeration, thermistor readings, and the way back to the stock firmware first.

## Todo
- [x] flash size: user decision 2026-12-08: treat the part as 1 MiB of flash (effectively an H753 die); no bench read needed. Application at 0x0802_0000, so 896 KiB for the image.
- [x] H750 variant in chip/h7.rs, build target, RAM layout, board-file mcu
- [x] Sovol Zero main board file (configs/boards/)
- [x] hwtest beans: 323 to 328 under the epic ksk-uxtd (hwtest: Sovol Zero main board (H750)): ksk-47c4 (323, the way back to the stock firmware, first), ksk-r02h (324, first boot from Katapult at 0x0802_0000), ksk-zxbe (325, USB enumeration on OTG_FS, identify, the Katapult request slot), ksk-eoig (326, crystal and clock tree), ksk-54a2 (327, flash above 128 KiB), ksk-i34q (328, thermistors on ADC1)


## User input 2026-12-08

- Flash: assume 1 MiB (the part is effectively an H753).
- Stock printer config for board facts (pins etc.): the user's stock printer config (local copy, not committed; read for facts only, never commit, copy no structure/comments).

## Summary of Changes

Built on branch `h750` (not run on hardware; hwtests 323 to 328 remain).

- **Build table** (`kiseki_board::build_target`): row `STM32H750VB` (family H7, feature `stm32h750vb`, profile release, the small profile only for a `flash-kib 128` override); `ChipFamily::of_chip` takes `STM32H750*`; UID address 0x1FF1_E800 (RM0433 Rev 9 §61.1, p. 3276); `BuildTarget::build_command` (the H750's is `cargo build-h750`). Aliases `build-h750`/`clippy-h750` in `fw/.cargo/config.toml`; Cargo feature `stm32h750vb` (time driver TIM3 as on the H723).
- **fw-support** (`chip.rs`): `H7Part` (H723, H750; `cfg(h7_part)`), `usb_periph(chip)` (H750: `USB_OTG_FS`), `h7_thermistor_adc(part, ..)` (H750: ADC1 pins only), `adc_parts(chip, ..)`. RAM stays the first 128 KiB of the AXI SRAM at 0x2400_0000 for both parts (slot 0x2401_FFF8).
- **Firmware** (`chip/h7.rs`, `h7/adc1.rs`, `build.rs`): OTG_FS on PA11/PA12 (bind, peripheral, the bus-reset register block), NVIC 150 lines, supply config only for the H723 (embassy writes the LDO itself on RM0433 parts), ADC1 reads DBGMCU_IDC.REV_ID and writes ADC_CR's BOOST by silicon revision (revision V 0x2003: BOOST[1:0] = 10 at bits 9:8; revision Y 0x1003: its one BOOST bit at bit 8 = 1, user decision 2026-12-08; `h7_adc12_cr::h750_boost` in fw-support, host-tested), and stays out of service on any other revision. Module docs cite RM0433 Rev 9 and DS12556 Rev 8 with pages. Clock tree unchanged: 25 MHz / 4 x 128 = 800 MHz VCO, 400 MHz VOS1, TIM2 200 MHz, 20 kHz tick, the H723's step-rate estimate.
- **Board file** `configs/boards/sovol-zero-main.board.kdl`: from Sovol's published pin definition and the stock config (facts only). `flash-kib 1024` with Katapult at 0x20000 (896 KiB window); links usb (PA11/PA12) and can (FDCAN1 PB8/PB9, not buildable on H7 yet); steppers X/Y/Z without `driver` (TMC5160 on bit-banged SPI: ksk-4jik; TMC2209 on PA6: ksk-on50); BED heater PD12; three fans; TB (PC5), TC (PC4) with UNVERIFIED 4.7K pull-ups; five inputs; `led "LED1"` (PD13, the light) as the status LED; two neopixel lines; EXP1/EXP2/PRESSURE headers.
- **Image**: `cargo build-fw sovol-zero-main --board` 129 560 bytes of 917 504 (14.1 %, budget 85 %); the bench-stream image 137 884.
- **Katapult MCU-string check** (`kiseki_flash::mcu_matches`): an H750 board accepts a Katapult reporting `stm32h750`, `stm32h743` or `stm32h753` (the same die; user decision 2026-12-08), and refuses any other chip (H723, G0B1, H742); an H723 board still refuses an H743/H750 string (tests both ways).
- **USB clock** (review finding 1): on the H750 the CRS's sync input is rewritten to OTG2's SOF (CRS_CFGR.SYNCSRC = 00, RM0433 Rev 9 Table 87, p. 507) with the counter stopped, before the USB driver starts; embassy's 10 is OTG HS1 on RM0433 parts, which this board never enables, so HSI48 was untrimmed. H723 images byte-identical (Manta) or differing only in defmt log indices (Octopus, 5 bytes) against main.
- **Katapult request at both slots** (finding 3; user decision 2026-12-08): on the H750 also at the DTCM's end 0x2001_FFF8 plus a dummy word (`store_katapult_request_dtcm`, inline asm; unsafe register entry); the image links nothing in the DTCM.
- **Katapult transport** (finding 4): the Zero's Katapult enumerates as plain USB serial (CDC-ACM), as the user states (not measured; hwtest 323 records the VID:PID).
- **Review fix round** also: EXP2 pins 3/5 follow the pin definition (PC6/PC7), the disagreement with the stock names described, UNVERIFIED; X/Y documented as not running at all until the TMC5160s are configured over SPI; probe-rs wording (the H750's known flash ends at 0x0801_FFFF); the small-H7 build hint in `build.rs`; hwtests: 323 records Katapult's USB id and requires a recovery path independent of the running image (candidates listed, field filled at the bench), 324 requires it before the first flash and watches PD12 during Katapult's wait, 325 checks the CRS trim and a warm USB run, 326 reads the silicon revision from the marking, 328 checks the pull-up independently of the stock firmware. ADC1's bring-up cause is not host-visible: bean ksk-1y34.
- Docs: fw/README.md ("STM32H750" section, build lines), docs/dev/12-status.md, docs/user (hardware status, building, flashing), docs/board-definition.md, AGENTS.md check lines. Reference PDFs saved in ~/proj/kiseki-docs (RM0433 Rev 9, DS12556 Rev 8, Sovol pin definition).
