---
# ksk-azro
title: 'EBB36 CAN image latches InterruptPriority 1 s after boot: NVIC line 21 (TIM16/FDCAN1_IT0) not at the scheme level'
status: completed
type: bug
priority: critical
created_at: 2026-12-06T03:02:30Z
updated_at: 2026-12-06T03:17:26Z
---

Found by hwtest 268 (ksk-yods), 2026-12-05, main 2669635c: the first boot of a Kiseki EBB36 image on real hardware (Trident toolhead 1, EBB36 V1.2, board-mode image id trident-ebb36-t1, link can 1 Mbit/s, log off, build hash 0xdff0651322b01d1d, flashed via Katapult over CAN). The board boots, joins CAN and answers Identify, but reports
  Fault { source: System, code: InterruptPriority, severity: Shutdown, tick: 8038080, detail: 22 }
  'locked out until reset: interrupt priorities differ from the firmware's scheme'.
tick 8,038,080 at 8 MHz = 1.005 s after start (the re-check once the drivers have been created). By kiseki_fw_support::irq_prio::fault_detail, detail 22 = first wrong line 21 + 1, top bit clear (SysTick correct). On the STM32G0B1, NVIC line 21 is the shared TIM16 / FDCAN1_IT0 vector: the CAN driver's interrupt (Embassy's FDCAN binding, or our own setup) ends up at a level other than the scheme's 2. Every CAN image is affected (the SKR images use USB, which is why this was not seen before). Motion, enables and heating are refused until reset, so the EBB36 is unusable. Reproduce: flash any EBB36 CAN image, `kiseki-device --can can0 --id <id> identify`. A debug-probe log (logging-on image with a free status pin) would show the 'interrupt priorities read back' line with the full read-back. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-268.md.

## Todo

- [x] Root cause
- [x] Fix: every priority handed to embassy-stm32 through `chip::hal_priority()`; CAN IT0 and IT1 set explicitly
- [x] Host tests: G0B1 driver-line table incl. both FDCAN lines, the field fault reproduced (detail 22), source guard against named `Priority::P<n>`
- [x] Audit of every image (G0 USB/CAN, EBB36 USB, H723, RP2040)
- [x] fw/README.md
- [x] hwtest 269 (ksk-bmh6) for the board check

## Findings

**Root cause.** embassy-stm32 0.6.0 enables embassy-hal-internal's `prio-bits-4` feature for *every* chip (its Cargo.toml, dependency `embassy-hal-internal`, features `cortex-m`, `prio-bits-4`). So `Priority::P2` is the byte 0x20 on the G0B1 too. The G0B1 implements two priority bits (the top two of each byte), so 0x20 is stored as 0x00: level 0, the same as SysTick. `can_link::run` called `board::CAN_IT0.set_priority(Priority::P2)` (TIM16_FDCAN_IT0, line 21) after boot had set every line correctly to 0x80. The "after start" re-check then read line 21 at level 0, giving detail 22. Embassy's FDCAN driver sets no priority itself (it unpends and enables IT0/IT1 in `CanConfigurator::new`, so `main` stores the priorities just before that call). TIM16 is used only by `entropy::lsi_jitter`, by polling, with no interrupt and no priority store. IT1 (TIM17_FDCAN_IT1, line 22) kept boot's level. The scheme itself was right: both shared vectors belong at HAL, so the check was not loosened.

**Same class elsewhere.** `chip::g0::hal_interrupt_config` also used `Priority::P2` for embassy's DMA lines in `init`, which made them level 0 for a moment. That was harmless because `set_interrupt_priorities` overwrites every line straight after `init`, and it is now fixed too. H723: `P2` = 0x20 is right with 4 bits; it now goes through the same helper. RP2040: embassy-rp 0.10.0 uses `prio-bits-2` (matching the chip), sets DMA_IRQ_0 and IO_IRQ_BANK0 to P3 only inside `init`, and our boot overwrites every line afterwards. No embassy-stm32 driver bound by any image (USB, FDCAN, I2C, USART, time driver) stores a priority after `init`; the only one is the DMA in `init`. Affected images: every STM32G0 CAN-link image (EBB36 CAN; any G0 board with a CAN link). Not affected: SKR (USB), EBB36 USB, H723, RP2040.

**Fix.** `irq_prio::embassy_stm32_byte(level, prio_bits)` gives the chip's register byte, which embassy's `Priority::from` keeps unchanged (it returns None for a chip the 4-bit enum cannot carry). `chip::hal_priority()` is computed in a const, so the build fails if the enum cannot carry the level, and it is used for the DMA config (G0, H7) and for both FDCAN lines (`can_link::set_can_priorities`, IT0 and IT1, generated `board::CAN_IT1`). The re-check is unchanged.

**Tests (kiseki-fw-support, host).** `irq_prio::tests::embassy_stm32_bytes_per_chip`, `g0_can_image_lines_after_driver_start` (every line in `G0B1_DRIVER_LINES` incl. TIM16_FDCAN_IT0/TIM17_FDCAN_IT1, both schemes; the old `P2` store reproduces detail 22), `h7_named_p2_is_hal`, `priority_stores_go_through_hal_priority` (fails on any use of the name `Priority`, `set_priority(`, `set_priority_with_cs(` or `_interrupt_priority` in kiseki-fw-stm32/kiseki-fw-rp sources outside `chip/mod.rs` that is not through `hal_priority()`; checked to fail on planted `Priority::*`, `Priority as`, `Priority::from`, `.set_priority(0x20u8.into())`, `_interrupt_priority =` and a braced import). `chip/g0.rs` checks the table's line numbers against embassy-stm32's `Interrupt` at compile time.

Board check: hwtest 269 (ksk-bmh6).

## Summary of Changes

Every priority handed to embassy-stm32 now goes through `chip::hal_priority()` (a named `Priority::P2` is level 0 on the G0B1). `main` stores the FDCAN IT0/IT1 levels (`can_link::set_can_priorities`) just before `CanConfigurator::new`, which is what enables the lines. The host source guard checks every priority store site. The boot re-check is unchanged. `fw/README.md` and `docs/protocol.md` updated. Only hwtest 269 (ksk-bmh6, CAN traffic from power-up so the interrupt fires before the re-check) remains.
