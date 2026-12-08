---
# ksk-fxtx
title: 'Sovol Zero toolhead board file: the remaining pins'
status: todo
type: task
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-08T21:16:16Z
blocked_by:
    - ksk-1r0z
---

configs/boards/sovol-zero-toolhead.board.kdl (ksk-ve3r) holds only the CAN link, the crystal and the Katapult layout. Add the toolhead's heater, thermistor (pin and pull-up), fans, extruder stepper and its TMC driver (UART pin, address, sense resistor), endstop or probe inputs, status LED, and the I2C2 / SPI2 buses of the eddy probe and the LIS2DW, each with its source.

Needs the pin facts: the user's stock printer config for the Zero (read for printer facts only, never committed; ask the user for the file) or a vendor pinout/schematic. Also the exact part (hwtest 333, ksk-1r0z) for mcu and flash-kib.

Then: drop KISEKI_STATUS_PIN=PC13 from the check block lines (AGENTS.md, fw/README.md) once the board has an led, and add the motion functions to check-tick-code.sh's F1 list once it has a stepper.
