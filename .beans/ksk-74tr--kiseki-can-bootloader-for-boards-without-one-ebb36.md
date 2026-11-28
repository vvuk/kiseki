---
# ksk-74tr
title: Kiseki CAN bootloader for boards without one (EBB36)
status: todo
type: feature
created_at: 2026-11-28T00:57:38Z
updated_at: 2026-11-28T00:57:38Z
---

The EBB36 CAN V1.2 ships without a bootloader; Kiseki CAN firmware is flashed over ROM DFU (BOOT button + USB-C) or SWD (fw/README.md). kiseki/bootloader/enter answers NotSupported: entering the ST ROM bootloader from the application needs a jump (unsafe, forbidden) or reprogramming option bytes (nBOOT_SEL/nBOOT0; the chip would then boot to ROM until reflashed), neither cheap nor safe. Design a small Kiseki CAN bootloader (reserved id 0x7B0 per docs/protocol.md; RAM-magic + reset entry like the Katapult path; flash over CAN with kiseki-cli). Do not speak Katapult's or Klipper's protocol. Design first; nothing built.
