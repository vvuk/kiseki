---
# ksk-a3rq
title: 'RP2040 reset cause: a ROM REBOOT (flash, bootloader exit) is reported as a watchdog timeout'
status: todo
type: bug
created_at: 2026-12-02T21:50:50Z
updated_at: 2026-12-02T21:50:50Z
---

Hardware session 2026-12-02 (BTT Eddy USB, first flash, tests 233/234): after every PICOBOOT REBOOT into the application, `kiseki-cli identify` reports `reset_cause.independent_watchdog: true` and prints 'WARNING: the last reset was the hardware watchdog: the firmware hung or faulted'. The ROM reboots through the watchdog, so WATCHDOG.REASON reads TIMER (`fw/kiseki-fw-rp/src/status.rs` `reset_cause`). Tests 211 and 219 expect a fresh reset, not a watchdog timeout. Not yet observed: the cause after a power-on (expected `power`).

- [ ] Tell a ROM/SDK reboot from a real watchdog timeout (for example the watchdog scratch registers the ROM reboot uses; check the RP2040 datasheet, sections 2.8 and 4.7) and report it as `software`
- [ ] Hardware check: identify after --flash shows no watchdog warning; a real hang still does
