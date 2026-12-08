---
# ksk-uxtd
title: 'hwtest: Sovol Zero main board (H750)'
status: todo
type: epic
created_at: 2026-12-08T19:43:48Z
updated_at: 2026-12-08T19:43:48Z
---

Hardware tests of this area, one hwtest bean each (beans list -S hwtest). Common setup: docs/hardware-test-queue.md.

Board: the Sovol Zero's main board, configs/boards/sovol-zero-main.board.kdl (STM32H750, 25 MHz crystal, Katapult with the application at 0x0802_0000, USB to the H616 host on the same PCB). Firmware: cargo build-fw sovol-zero-main --board (thumbv7em-none-eabihf, chip feature stm32h750vb; fw/README.md "STM32H750"). Bean ksk-dobv.

On the Zero this MCU is also the host's USB-to-CAN bridge to the toolhead (ksk-pg52, not built). While a Kiseki image runs on it, the toolhead (extruder, hotend, X endstop, eddy probe) is unreachable and the printer cannot print: these tests are about the main board alone. Kiseki cannot configure the X/Y TMC5160s (ksk-4jik; until configured over SPI they stay disabled, CHOPCONF.TOFF = 0, so X and Y cannot move at all) or the Z TMC2209 on PA6 (ksk-on50; it would run at its default current), so no test here moves a motor.

There is no SWD header on Sovol's pin definition: no RTT logs. Results come over the USB link (identify, system info, boot checks) and from the LED1 light, which is this board's status LED in Kiseki.

Order: the way back to the stock firmware first (323), including a recovery path that does not depend on the running image, then the first boot (324) and the rest. Stop at the first unexpected result.
