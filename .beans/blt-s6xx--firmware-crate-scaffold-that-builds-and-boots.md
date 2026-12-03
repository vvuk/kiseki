---
# blt-s6xx
title: Firmware crate scaffold that builds and boots
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-12-02T12:00:00Z
parent: blt-ekw6
blocked_by:
    - blt-6k02
---

New fw/ crate for the board on Embassy: memory layout, clocks, panic/defmt over the debug probe, blinky. Outside the host workspace default members so cargo test still works on the host.

- [x] Builds for the target in release
- [ ] Flashes and boots via debug probe (user)
- [x] Flash/RAM size reported

## Progress 2026-11-25

- `fw/` is a separate Cargo workspace; crate `fw/kiseki-fw-stm32` (one crate
  per chip family, board chosen by `KISEKI_BOARD`, chip by Cargo feature
  checked against the board file). embassy-stm32 0.6.0, embassy-executor
  0.10.0, embassy-time 0.5.1 (TIM3 time driver, 1 MHz tick).
- build.rs generates memory.x (FLASH 0x0800_2000 len 0x7e000 from flash-kib and
  the bootloader offset; RAM 144 KiB from a temporary per-chip table, see
  blt-epcd) and board constants (HSE, PLL M, status LED pin, board hash).
- main: HSE 8 MHz -> PLL -> 64 MHz, defmt/RTT, panic-probe, 1 Hz blink on PD8.
- Build inputs KISEKI_BOARD / KISEKI_LINK / KISEKI_BOOTLOADER / KISEKI_FLASH_KIB
  via kiseki-board `Board::resolve(DeviceChoices)`.
- Release size: text 8616 B (.vector_table 188, .text 7344, .rodata 1084),
  .data 80 B, .bss 92 B + .uninit 1024 B (defmt-rtt buffer).
- fw/README.md: probe-rs and SD-card (firmware.bin) steps.
- Remaining: flash and boot on the board with a probe (user).

- [ ] hardware check: see hwtest 1, #2



## Summary of Changes (stale-beans audit 2026-11-30)

Firmware crate scaffold builds and has booted on the SKR Mini E3 V3.0 (see AGENTS.md status). Remaining formal checks: #1 and #2 in docs/hardware-test-queue.md.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 001 (ksk-hrmo, todo)
- hwtest 002 (ksk-thgt, todo)
