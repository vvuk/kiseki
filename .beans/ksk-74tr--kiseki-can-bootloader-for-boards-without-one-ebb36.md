---
# ksk-74tr
title: Kiseki CAN bootloader / ROM DFU entry, only for boards without Katapult
status: todo
type: feature
priority: low
created_at: 2026-11-28T00:57:38Z
updated_at: 2026-11-28T01:25:07Z
---

The EBB36 CAN V1.2 ships without a bootloader; Kiseki CAN firmware is flashed over ROM DFU (BOOT button + USB-C) or SWD (fw/README.md). kiseki/bootloader/enter answers NotSupported: entering the ST ROM bootloader from the application needs a jump (unsafe, forbidden) or reprogramming option bytes (nBOOT_SEL/nBOOT0; the chip would then boot to ROM until reflashed), neither cheap nor safe. Design a small Kiseki CAN bootloader (reserved id 0x7B0 per docs/protocol.md; RAM-magic + reset entry like the Katapult path; flash over CAN with kiseki-cli). Do not speak Katapult's or Klipper's protocol. Design first; nothing built.



**2026-11-27, user decision: every board has Katapult installed.** The EBB36 board file now declares `bootloader "katapult" offset=0x2000` and `kiseki/bootloader/enter` reboots into Katapult over CAN as on USB. This bean (ROM bootloader entry, or a Kiseki CAN bootloader) is only for boards without Katapult (`KISEKI_BOOTLOADER=none` builds); lower priority.
