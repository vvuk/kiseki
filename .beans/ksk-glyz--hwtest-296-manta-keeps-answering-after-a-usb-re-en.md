---
# ksk-glyz
title: 'hwtest 296: Manta keeps answering after a USB re-enumeration during driver traffic (ksk-1kvk)'
status: completed
type: task
priority: high
created_at: 2026-12-07T06:09:05Z
updated_at: 2026-12-07T17:49:38Z
parent: ksk-ucrl
---

Closes: ksk-1kvk on hardware (the bus-reset IN abort, `chip::usb_bus_reset`, `kiseki_fw_support::otg_in_abort`).

Equipment: Trident, Manta M8P V2.0 on bigfoot behind the on-board hub; J-Link on SWD for RTT (`probe-rs attach --chip STM32H723ZETx <elf>`, no reset).

Setup: an image with ksk-1kvk (`cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main`, flashed by Katapult). Daemon running, drivers attached. RTT attached throughout.

Do:
1. Start driver traffic that keeps replies flowing on the bulk IN endpoint: `STALLGUARD_TUNE AXIS=X` (homed), or a loop of `driver read 0 drv_status` through the daemon.
2. During it, force a re-enumeration of the Manta: `echo 0 > /sys/bus/usb/devices/<port>/authorized; sleep 1; echo 1 > .../authorized`, or unbind/rebind the hub port (`/sys/bus/usb/drivers/usb/unbind` / `bind` with the Manta's port id), or a natural hub reset (`clear tt` in the kernel log). Repeat 10 times, at different points (idle, during a tune move, during the homing current restore).
3. After each: `kiseki-device --serial <manta by-id> identify` (daemon stopped, or let the daemon reconnect) within 5 s of the by-id node returning.

Expected: identify answers every time; the daemon reconnects. RTT: `USB disconnected` / `USB configured`, and at the resets that interrupted a transmission `USB reset: IN endpoints 0x4 had a transfer in flight: stopped (still enabled: 0x0, flush late: 0x0)` (bulk IN is endpoint 2, EP 0 is bit 0x1; the bits may differ); never `still enabled` or `flush late` non-zero. Each port open logs `USB host session: dtr true`. Record how many of the 10 resets logged the abort line, and the `usb-handle` figure of the status window that contains each identify (non-zero expected). Old motion stopped at the reset (HostLost), motors released by the host-loss timer if no host comes back (as before).

If it fails: with the board deaf, read OTG_HS registers over SWD without reset (DIEPCTL1/2 at 0x40040920/0x40040940, DIEPTSIZ2 0x40040950, DTXFSTS2 0x40040958, DOEPCTL1 0x40040B20, DOEPTSIZ1 0x40040B30) and the RTT status lines (usb-handle work max). Recovery: a single SWD reset, done by the user; never two in quick succession (`probe-rs reset` twice enters Katapult by its double-reset entry, RESULTS-trident-sensorless-1.md part 4), else a power cycle.

Implementation: ksk-1kvk

## Result 2026-12-07 (coordinator, main 8ad30bfc): passed for the deaf case

All three boards on main 8ad30bfc (schema dbdf573fde176bcc; flashed with the previous deploy's tools because the new host cannot read a board on the old schema). The procedure that made the unfixed image deaf at its 6th reset (part 4): no daemon, a loop of `kiseki-device driver read 0|1 ioin` while `sudo usbreset` port-resets the Manta, identify after each. 20 resets: identify answered every time. RTT: 20 `USB configured`; one reset interrupted a transfer: `USB reset: IN endpoints 0x4 had a transfer in flight: stopped (still enabled: 0x0, flush late: 0x0)`, and the board answered after it (the case that wedged the old image). One `dropped frame: Malformed` 3 s after that reset (likely ksk-vcxh, an OUT packet kept across the reset; the link continued). Not done: the daemon-reconnect variant, resets during a tune move or the homing current restore, the `usb-handle` per-window figures. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 5).
