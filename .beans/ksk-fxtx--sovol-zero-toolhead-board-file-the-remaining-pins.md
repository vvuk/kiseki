---
# ksk-fxtx
title: 'Sovol Zero toolhead board file: the remaining pins'
status: completed
type: task
priority: normal
created_at: 2026-12-08T21:16:16Z
updated_at: 2026-12-09T05:36:12Z
blocked_by:
    - ksk-1r0z
---

configs/boards/sovol-zero-toolhead.board.kdl (ksk-ve3r) holds only the CAN link, the crystal and the Katapult layout. Add the toolhead's heater, thermistor (pin and pull-up), fans, extruder stepper and its TMC driver (UART pin, address, sense resistor), endstop or probe inputs, status LED, and the I2C2 / SPI2 buses of the eddy probe and the LIS2DW, each with its source.

Needs the pin facts: the user's stock printer config for the Zero (read for printer facts only, never committed; ask the user for the file) or a vendor pinout/schematic. Also the exact part (hwtest 333, ksk-1r0z) for mcu and flash-kib.

Then: drop KISEKI_STATUS_PIN=PC13 from the check block lines (AGENTS.md, fw/README.md) once the board has an led, and add the motion functions to check-tick-code.sh's F1 list once it has a stepper.


## Summary of Changes
- configs/boards/sovol-zero-toolhead.board.kdl: from the user's stock setup, checked against DS5792 Rev 13 Table 5 and RM0008 Rev 21: stepper E (step PA8, dir PA9, enable PA11 active low) with a soldered TMC2209 on its own line PA12 (address 3, 0.150 ohm); heater HE PB7; pwm-outputs PART-FAN PB0 and HOTEND-FAN PA6 (tachometer PA1 noted only); thermistor TH PA5 with 11 500 ohm pull-up; input X-STOP PA10 (MCU pull-up, external pull unverified); i2c-bus I2C2 (SCL PB10, SDA PB11, no remap); accelerometer LIS2DW kind lis2dw on SPI2, CS PB12. No led (none in the stock setup); no eddy-probe node (where the LDC1612 sits is not known); no USB link (PA11/PA12 are the extruder's; the board loader refuses one added).
- Refusals: socket lines (comm-pin) refused on every non-H7 chip by one function (kiseki_fw_support::tables::socket_lines) called from build.rs and from cargo build-fw's plan (so --print refuses too), naming the motor, ksk-hyb4 on the F1 and unused-motors as the way out; the F1 I2C refusal names ksk-6afm; an accelerometer of kind lis2dw is refused naming ksk-bthe, ksk-iwoq.
- Check lines (AGENTS.md, fw/README.md, 12-status) build the toolhead with unused-motors "E" / KISEKI_UNUSED_MOTORS=E; KISEKI_STATUS_PIN=PC13 stays (no LED known); check-tick-code.sh's F1 list unchanged (no motion code in an F1 image until ksk-hyb4).
- Tests: fw-support f1_toolhead_resources_and_its_socket_line (tables, refusal, park, USB-link pin clash), existing F1 table tests adapted to the fuller board; fwbuild the_f1_toolhead_refuses_what_its_image_cannot_run.
- Docs: fw/README toolhead section, 12-status, user guide 04 and 11, hardware-test-queue; hwtests 334, 336, 338 and the epic amended; new hwtest 345 (ksk-p8kz, X endstop).
- Deferred: ksk-hyb4 (driver line, then drop unused-motors and add the F1 motion functions), ksk-6afm, ksk-bthe/ksk-iwoq, the toolhead's status LED (unknown).

Hardware tests: 334, 336, 338, 345 (ksk-p8kz).
