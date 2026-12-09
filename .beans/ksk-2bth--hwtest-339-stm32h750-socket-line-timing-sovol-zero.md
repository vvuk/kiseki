---
# ksk-2bth
title: 'hwtest 339: STM32H750 socket-line timing (Sovol Zero Z line PA6)'
status: todo
type: task
priority: normal
created_at: 2026-12-09T01:05:09Z
updated_at: 2026-12-09T18:04:33Z
parent: ksk-uxtd
blocked_by:
    - ksk-zxbe
---

Hardware test 339 (Sovol Zero main board). Implementation: ksk-on50. Blocked by hwtest 325.

Closes: the timer-paced DMA single-wire line on the STM32H750 (docs/tmc2209.md 'Socket lines': TIM7/TIM6 + DMA2 streams 0/1 through DMAMUX1 channels 8/9, RM0433 Rev 9 section 17.3.2 p. 696, Table 124 p. 697), on the Zero's Z line PA6 (a soldered TMC2209 at address 3).

- [ ] **Equipment:** Sovol Zero main board, motor supply on (the TMC2209's logic runs from VM), logic analyser on PA6 (the Z driver's PDN_UART; find a test point or the driver pin, UNVERIFIED where).
- [ ] **Firmware:** cargo build-fw sovol-zero-main --board (the boot log, if any, and the build output show SOCKET_LINE_PINS [-, -, PA6]); kiseki-device on USB.
- [ ] **Do:** kiseki-device driver attach 2 tmc2209 3; driver read 2 ioin 200 times; driver read 2 gconf; driver write 2 gconf <value>; driver read 2 gconf; capture a read and a write on the analyser.
- [ ] **Expected:** no errors (200/200 reads ok), IOIN version 0x21, the write read back; on the analyser bits 8.68 us +- 0.2 us, 12 bit times of idle before the frames, the line released (input, pull-up) right after our last stop bit, the reply starting SENDDELAY bit times later (8 at reset, 24 after the host wrote SLAVECONF 2), clean low levels. Record: the line's idle level and rise time (what pull-up the board fits on PA6, UNVERIFIED), the release delay after our stop bit.



Note (ksk-0dnm, driver-table slice 2): the line constants are now the driver table's: the build shows DRIVER_PINS ["-", "-", "PA6"] (SOCKET_LINE_PINS is gone); the Z line is a soldered entry, so board mode needs no socket-modules. The job runs in the one driver task (drivers.rs).

Note (ksk-bg41, driver-table slice 3): `kiseki/driver/attach` and `kiseki-device driver attach` are gone (the command now fails naming cargo build-fw). Build the image with the modules instead (a printer config naming them, or board mode with --config-node 'firmware { socket-modules "..."; }'); `driver info` then shows each one, gated until `driver setup`. A soldered line driver (Sovol Z) is in every image of its board. Images built before slice 3 are refused (SCHEMA_HASH changed): rebuild. Slice 4 (ksk-qu3g) rewrites the steps.
