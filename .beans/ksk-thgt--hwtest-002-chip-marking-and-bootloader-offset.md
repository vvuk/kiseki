---
# ksk-thgt
title: "hwtest 002: Chip marking and bootloader offset"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 2 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 2" or "#2" mean this bean).

Implementation: blt-s6xx

- [ ] **Closes:** board-file UNVERIFIED notes (mcu, flash-kib); report in blt-s6xx.
- **Equipment:** magnifier or phone camera; debug probe.
- **Do:** read the marking on U1. Then
  `probe-rs info` and, to see what is at the start of flash,
  `probe-rs read --chip STM32G0B1RE b32 0x08000000 8`.
- **Expected:** marking `STM32G0B1RET6` (512 KiB) or `STM32G0B1RCT6`
  (256 KiB). The first words are a vector table (initial SP `0x2000xxxx`,
  reset vector `0x0800xxxx` below `0x08002000`), i.e. a bootloader occupies the
  first 8 KiB. If it is RCT6, rebuild with `--config-node 'flash-kib 256'` and fix the
  board file (`mcu "STM32G0B1RC"`, `flash-kib 256`). If the board has Katapult
  instead of the stock SD-card bootloader, note its offset (blt-0fv4).
