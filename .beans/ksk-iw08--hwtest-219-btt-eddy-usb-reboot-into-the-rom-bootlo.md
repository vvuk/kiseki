---
# ksk-iw08
title: "hwtest 219: BTT Eddy USB: reboot into the ROM bootloader by software (ksk-cmut)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 219 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 219" or "#219" mean this bean).

Implementation: ksk-cmut

- [ ] `kiseki-device --serial PATH bootloader`: the reply says `RomUsb`, the
  CDC-ACM device disappears and the `RPI-RP2` drive appears within 2 s
  without pressing BOOTSEL; then `cargo build-fw btt-eddy-usb --board
  --config-node 'link "usb" id="eddy"' --flash --usb-path <its port>` flashes it and it
  reboots into it (or copying the UF2 by hand);
  `system info` then reports a fresh reset (not a watchdog timeout).
- [ ] With the probe configured and streaming: the same; the host sees the
  session end (no fault on the SKR when no stop group is armed).

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** through the flash tool, not `kiseki-device bootloader`: see #234 (the reboot request reaches the ROM bootloader on the same port without BOOT; the cause after the flash reads as a watchdog timeout, ksk-a3rq). The streaming case was not done.
