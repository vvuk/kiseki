---
# ksk-klkn
title: 'hwtest: Sovol Zero toolhead (STM32F103, CAN)'
status: todo
type: epic
created_at: 2026-12-08T21:14:48Z
updated_at: 2026-12-08T21:14:48Z
---

Hardware tests of the Sovol Zero toolhead board (STM32F103, bxCAN), one hwtest bean each (beans list -S hwtest). Common setup: docs/hardware-test-queue.md, section "Sovol Zero toolhead (STM32F103)".

Firmware: the board file configs/boards/sovol-zero-toolhead.board.kdl holds the CAN link only (pins of the heater, thermistor, fans, stepper and LED are not known yet), so most tests below need the board file completed first (the stock printer config or a vendor document for the pins). Build: cargo build-fw sovol-zero-toolhead --board --config-node 'firmware { status-pin "<the toolhead's LED pin>"; }' (or from a printer config once one exists); F1 images are built for the assumed STM32F103xE (512 KiB flash, 64 KiB RAM; user decision 2026-12-08) at opt-level 2 with logging on; hwtest 333 confirms the part before anything is flashed. Flash over CAN with Katapult (8 KiB, app at 0x0800_2000, 1 Mbit/s). Host: the CAN adapter as can0 at 1 Mbit/s, sample-point 0.75, as in fw/README.md "CAN link"; candump -e can0 in a second terminal. Implementation: ksk-ve3r.
