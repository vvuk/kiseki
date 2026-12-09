---
# ksk-uwvy
title: 'hwtest 343: STM32F103 USB link (CDC-ACM, Katapult over USB, re-enumeration)'
status: todo
type: task
created_at: 2026-12-09T04:24:35Z
updated_at: 2026-12-09T04:24:35Z
parent: ksk-klkn
---

Closes: the F1 USB link of ksk-pirk (chip/f1.rs usb_driver, UsbIrqs on USB_LP_CAN1_RX0, 48 MHz from the 72 MHz PLL / 1.5, the 10 ms D+ low detach before the driver starts, Katapult over USB from 0x0800_2000).

THERE IS NO BOARD FOR THIS YET: no STM32F103 board with its USB wired is known to the project (the Sovol Zero toolhead stays CAN). The image has only been built, for the fixture fw/test-configs/boards/stm32f103-usb-check.board.kdl (fw/test-configs/f1-usb.kdl). This test needs a real F103 board with USB, its own board file (facts from a document or the board, not guessed) and a fixed 1.5 kOhm D+ pull-up (only a fixed pull-up is supported).

Equipment: that board on the host's USB, an SWD probe for recovery, Katapult (USB build) at 0x0800_2000.

Do:
1. Build and flash by SWD or Katapult: the board enumerates as 1209:0001 with the Kiseki strings and the device id as serial; /dev/serial/by-id shows it; kiseki-device identify answers (link USB, the build hash).
2. A short stream and a heater/fan command if the board has them; the link stays up for 10 minutes of idle and of traffic.
3. cargo build-fw ... --flash (Katapult over USB): kiseki/bootloader/enter, Katapult appears on the same USB port path, the image is written and verified, the device comes back under its id.
4. Reset by the reset button, by the IWDG (--features watchdog-test) and from Katapult: each time the host logs a disconnect and a fresh enumeration (the D+ detach), no stale tty.
5. The kernel log shows no enumeration errors on the crystal tree.

Expected: as described.

Implementation: ksk-pirk
