---
# ksk-nsy9
title: 'hwtest 265: logging-off EBB36 image boots, identifies over CAN and shows the LED patterns; a logging-on rebuild logs over RTT'
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:24:45Z
updated_at: 2026-12-06T01:24:57Z
parent: ksk-r7oy
---

Hardware test 265.

Implementation: ksk-npum

Body / Closes: ksk-npum (the logging-off default image and its
logging-on rebuild); needs boot, CAN discovery and the LED patterns first
(blocked_by the earlier hwtest beans that establish them: 050, 249, 250
and the CAN bring-up / LED pattern tests).

- **Equipment / Setup:** an EBB36 with a USB-CAN adapter and a debug
  probe; `cargo build-fw` with the tool for the logging-off default image
  of a printer config, and a logging-on rebuild through the config's
  `firmware { log #true }`. Also `KISEKI_STATUS_PIN` moved off PA13
  (SWDIO) for the RTT logging run, so SWD + RTT stay usable.
- **Do:**
  1. Build the EBB36 CAN image with logging off (the default) and flash
     it; boot it and run `kiseki-device devices --can can0` and bring-up;
  2. check the status LED patterns on boot, fault and overrun;
  3. rebuild the same config with `firmware { log #true }` (and a status
     pin moved off PA13), flash under reset, attach a probe and confirm
     the defmt logs stream over RTT.
- **Expected:** the logging-off image boots, is discovered over CAN and
  identifies (board hash differs from the logging-on image in `BOARD_HASH`
  only by the `log` option, as `--print` shows); the LED patterns are
  unchanged; the logging-on rebuild logs the boot and statistics lines
  over RTT with `KISEKI_STATUS_PIN` moved off PA13.
