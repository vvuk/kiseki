---
# ksk-wobj
title: "hwtest 211: BTT Eddy USB: identify and system info"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 211 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 211" or "#211" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-a3rq
Open issue: ksk-a3rq (the recorded result failed part of this test).

- [ ] `kiseki-device --serial PATH identify`: schema hash equal to the host's,
  board hash = `btt-eddy-usb`'s, link USB, `tick_rate_hz` 1000000,
  `motion_tick_ticks` 100, no motors, `max_steps_per_tick` 0,
  `max_message` 512, one probe, one ADC channel.
- [ ] `system info`: bootloader `RomUsb`, watchdog true, reset cause
  `power` after plugging in; after pressing a reset button or a debugger
  reset, `pin` (CHIP_RESET HAD_RUN / HAD_PSM_RESTART).

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** `identify`: schema hash 540fa43e8c9936a8 compatible, protocol 12, board hash e87deff6430b32ec, link Usb, `tick_rate_hz` 1000000, `motion_tick_ticks` 100, motors 0, `max_steps_per_tick` 0, `max_message` 512, queue depth 2, groups 2, `uid_hash` 2188297176596290489; `kiseki/thermal/info`: `adc_channels` 1, 12 bits, oversample 16, watchdog true. PASSED. System info (printed by `identify`; there is no `system` command): bootloader `RomUsb`, watchdog true. FAILED: the reset cause after the ROM's REBOOT is `independent_watchdog` with the hung-firmware warning (bean ksk-a3rq); the cause after a power-on or a pin reset was not observed. Cosmetic: `identify` prints a `Katapult CAN UUID` line for this USB RP2040 board. Fixed and re-run the same day (ksk-a3rq, branch fix-a3rq): after a flash from BOOTSEL and after a re-flash through the running image the cause is `software`, no warning; a test image that hangs 10 s after boot (not kept) comes back with `independent_watchdog` and the warning. Still not observed: power-on and pin reset.
