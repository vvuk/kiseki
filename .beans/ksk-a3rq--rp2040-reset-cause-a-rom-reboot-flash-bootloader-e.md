---
# ksk-a3rq
title: 'RP2040 reset cause: a ROM REBOOT (flash, bootloader exit) is reported as a watchdog timeout'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T21:50:50Z
updated_at: 2026-12-02T22:22:19Z
---

Hardware session 2026-12-02 (BTT Eddy USB, first flash, tests 233/234): after every PICOBOOT REBOOT into the application, `kiseki-cli identify` reports `reset_cause.independent_watchdog: true` and prints 'WARNING: the last reset was the hardware watchdog: the firmware hung or faulted'. The ROM reboots through the watchdog, so WATCHDOG.REASON reads TIMER (`fw/kiseki-fw-rp/src/status.rs` `reset_cause`). Tests 211 and 219 expect a fresh reset, not a watchdog timeout. Not yet observed: the cause after a power-on (expected `power`).

- [x] Tell a ROM/SDK reboot from a real watchdog timeout (for example the watchdog scratch registers the ROM reboot uses; check the RP2040 datasheet, sections 2.8 and 4.7) and report it as `software`
- [x] Hardware check: identify after --flash shows no watchdog warning; a real hang still does

## Summary of Changes

`fw/kiseki-fw-rp/src/status.rs`: the supervisor writes a mark to watchdog scratch 0 when it arms the watchdog and clears it before `reset_to_usb_boot`; `reset_cause` reports REASON timer as `independent_watchdog` only with the mark present, else `software`. It does not rely on what the ROM does with the scratch registers. Run on the Eddy USB 2026-12-02: flash from BOOTSEL and re-flash through the running image give `software`; a temporary image hanging 10 s after boot gives `independent_watchdog` with the warning. Docs: `docs/rp2040.md`, decisions row, hardware test 211 note. Power-on and pin causes still unobserved (test 211).
