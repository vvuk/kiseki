---
# ksk-79bs
title: Reboot-to-bootloader protocol endpoint and kiseki-cli command
status: completed
type: task
priority: normal
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-12-02T12:00:00Z
---

User decision 2026-11-26: the 1200-baud-close trigger is accepted; also build the protocol endpoint now (safe state, then Katapult request + reset; refused/ignored for non-Katapult bootloader kinds as with the 1200-baud path) and a kiseki-cli command, so flashing does not depend on stty. Part of blt-0fv4; the magic CAN frame remains for the CAN firmware work.


## Progress (2026-11-27)

- [x] kiseki/bootloader/enter (key 0x1e) and kiseki/system/info (key 0x1f) in kiseki-proto; fw-core: refuse NotSupported (kind without software entry) / MotorsMoving; accept = halt, release drivers, reply, ignore further messages; board code resets after BOOTLOADER_REBOOT_DELAY_MS (100 ms)
- [x] Firmware: supervisor waits 100 ms then the 1200-baud reset path (boot.rs)
- [x] Sim: device goes away (loop ends); host test in kiseki-sim
- [x] kiseki-cli bootloader (prints the flashtool command); identify prints SystemInfo
- [x] fw/README flashing section uses it; stty touch as fallback
- [ ] hardware check: hwtest 46


- [x] Request carries BOOTLOADER_MAGIC (BadMagic otherwise; tested)



## Summary of Changes (stale-beans audit 2026-11-30)

Endpoints kiseki/bootloader/enter and kiseki/system/info, firmware reset path, simulator behaviour, kiseki-cli bootloader and fw/README flashing are built and tested on the host. Hardware check owed: #46 (and #88 over CAN).

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 046 (ksk-gp2h, todo)
