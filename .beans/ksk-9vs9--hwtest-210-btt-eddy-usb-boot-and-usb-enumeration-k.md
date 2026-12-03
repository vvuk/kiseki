---
# ksk-9vs9
title: "hwtest 210: BTT Eddy USB: boot and USB enumeration (ksk-aqh1)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 210 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 210" or "#210" mean this bean).

Implementation: ksk-aqh1

Order for the Eddy USB: #210, #211, #217, #212, #218, #213, #219, #214,
#215, #216. Every test needs the user to plug, press BOOTSEL or look; #216
needs the user at the printer. RP2040 image of `fw/kiseki-fw-rp`
(default 100 kHz with internal pull-ups, `docs/rp2040.md`), flashed by the
build tool through the ROM bootloader (#233 first: it is the first flash
of the board; afterwards #234's re-flash through the running image).
Nothing else connected to the Eddy USB but the host's USB.

- [ ] Flashed by #233 (`cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"'
  --flash --usb-path <its port>` with BOOTSEL held at plug-in; if the tool
  cannot be used, the manual way: `cargo build-fw btt-eddy-usb --board`
  writes the UF2 next to the ELF, copy it to `RPI-RP2`); the board leaves
  BOOTSEL mode by itself;
  expected a CDC-ACM device `Kiseki device`, VID 1209 PID 0001, serial
  number = a device id derived from the flash unique id, stable across
  power cycles. If it does not boot: the second-stage bootloader
  (`boot2-generic-03h`) against the flash part (the user stated a flash
  clock divider of 4; check what embassy-rp's generic stage 2 uses).
- [ ] With a debug probe on SWD (optional): the boot log lines (board, device
  tick 1 MHz, motion tick 10 kHz, reset cause, watchdog on, no system
  clock error, probe bus 100 kHz with internal pull-ups).
- [ ] Unplug and replug 5 times, close and reopen the port 5 times: it
  enumerates each time; no watchdog reset (system info reset cause).

**Result 2026-12-02 (hardware session, BTT Eddy USB alone on USB port 7-1.2, main 7c382460, default image, build hash e87deff6430b32ec):** boots after the flash of #233 (embassy-rp's generic 03h stage 2 works with this flash part): CDC-ACM `Kiseki device`, manufacturer `Kiseki`, 1209:0001, serial number `eddy` (the baked `--device-id`, not an id derived from the flash unique id: the entry's expectation is out of date), `/dev/serial/by-id/usb-Kiseki_Kiseki_device_eddy-if00`; the kernel notes `not running at top speed` (full speed, expected). It enumerated after each of three flashes. Not done: the replug and reopen repeats (need the user), the SWD log.
