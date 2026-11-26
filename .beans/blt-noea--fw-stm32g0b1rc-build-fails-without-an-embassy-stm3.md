---
# blt-noea
title: 'fw: stm32g0b1rc build fails without an embassy-stm32 bank feature'
status: completed
type: bug
priority: normal
created_at: 2026-11-26T07:37:38Z
updated_at: 2026-11-26T07:37:47Z
parent: blt-ekw6
---

Found in independent review of the bullet-board and fw scaffold commits.

## Summary of Changes

The stm32g0b1rc feature now also enables embassy-stm32/single-bank (the 256 KiB G0B1 supports both bank modes; only the unused flash driver cares). RE is dual-bank only and needs nothing. Verified: an RC board file with --no-default-features --features stm32g0b1rc builds (text 8604 B). fw/README.md fixed, and documents that a missing or doubled chip feature fails in stm32-metapac's build script before ours can run. UNVERIFIED: the factory DUAL_BANK option-byte value on RC parts.
