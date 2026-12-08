---
# ksk-dobv
title: STM32H750 support (Sovol Zero main board)
status: in-progress
type: feature
priority: normal
created_at: 2026-12-08T19:20:45Z
updated_at: 2026-12-08T19:31:26Z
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
- [ ] H750 variant in chip/h7.rs, build target, RAM layout, board-file mcu
- [ ] Sovol Zero main board file (configs/boards/)
- [ ] hwtest beans


## User input 2026-12-08

- Flash: assume 1 MiB (the part is effectively an H753).
- Stock printer config for board facts (pins etc.): ~/tmp/crankyfrank-config (read for facts only, never commit, copy no structure/comments).
