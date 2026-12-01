---
# ksk-cmut
title: 'RP2040: host request to reboot into the ROM bootloader (BOOTSEL by software)'
status: todo
type: feature
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-01T20:46:29Z
---

PROPOSED in docs/rp2040.md: on the 1200-baud touch or kiseki/bootloader/enter, call the RP2040 ROM's reset-to-USB-boot function so the Eddy USB can be re-flashed without pressing BOOTSEL. Needs a BootloaderKind for the ROM and an unsafe ROM call (listed in decisions). From ksk-aqh1 stage 1.
