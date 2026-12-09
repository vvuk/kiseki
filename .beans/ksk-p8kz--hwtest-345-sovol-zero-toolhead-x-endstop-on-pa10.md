---
# ksk-p8kz
title: 'hwtest 345: Sovol Zero toolhead X endstop on PA10'
status: todo
type: task
created_at: 2026-12-09T05:21:11Z
updated_at: 2026-12-09T05:21:11Z
parent: ksk-klkn
blocked_by:
    - ksk-1y6p
---

Closes: the X endstop input of the toolhead board file (ksk-fxtx): input X-STOP on PA10, external-pull none (UNVERIFIED), read with the MCU pull-up, as in the user's stock setup.

Equipment: the toolhead on CAN in the printer, the X endstop switch connected; motors unpowered or the X carriage moved by hand.

Blocked by: hwtest 334 (boots, links). Build with firmware { unused-motors "E"; } until ksk-hyb4.

Do:
1. With the MCU pull-up on, read the input through the host (kiseki-device input read or the trigger state) with the carriage away from the switch and pressed against it: the two levels differ and match the switch (stock setup: pulled up, the switch pulls low when pressed, or the polarity recorded if not).
2. With the MCU pull-up off: record whether the line still reads a stable level with the switch open (tells whether the board fits an external pull; update external-pull in the board file).

Expected: as described.

Implementation: ksk-fxtx
