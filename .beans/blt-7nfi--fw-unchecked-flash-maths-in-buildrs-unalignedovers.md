---
# blt-7nfi
title: 'fw: unchecked flash maths in build.rs; unaligned/oversized offsets not validated'
status: completed
type: bug
priority: normal
created_at: 2026-11-26T07:37:38Z
updated_at: 2026-11-26T07:37:47Z
parent: blt-ekw6
---

Found in independent review of the bullet-board and fw scaffold commits.

## Summary of Changes

bullet-board: check_flash() (flash-kib 1..=16384, offset multiple of APP_ALIGN = 2 KiB, offset < flash) used for board files and for DeviceChoices overrides. fw build.rs uses checked arithmetic. BULLET_FLASH_KIB=4194304 and BULLET_BOOTLOADER=sd-card@0x2001 now fail with clear messages. Tests: flash_layout_checked.
