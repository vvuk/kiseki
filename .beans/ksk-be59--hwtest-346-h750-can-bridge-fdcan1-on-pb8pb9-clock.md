---
# ksk-be59
title: 'hwtest 346: H750 CAN bridge: FDCAN1 on PB8/PB9, clock, CCU bypass, enumeration on OTG_FS'
status: todo
type: task
priority: normal
created_at: 2026-12-09T05:18:42Z
updated_at: 2026-12-09T05:18:56Z
parent: ksk-r7oy
blocked_by:
    - ksk-zxbe
    - ksk-eoig
    - ksk-54a2
    - ksk-r02h
    - ksk-47c4
---

First hardware test of the H750 bridge image (ksk-px0s) on the Sovol Zero main board: cargo build-fw sovol-zero-main --board --config-node 'bridge "can" interface="can0"' (or KISEKI_BOARD=sovol-zero-main KISEKI_CAN_BRIDGE=can cargo build-h750 in fw/), flashed by Katapult at 0x0802_0000. Needs the plain image's first boot, USB and clock tree first (hwtests 324 to 326, blockers here with 323, the way back to stock, which comes first on the Zero; 327 if the image is past 128 KiB of flash, which it is: 147 272 bytes). Equipment: the Zero (main board with the bridge image, its toolhead on the board's CAN connector, termination checked: exactly two terminators; the board's transceiver and termination are not documented), the Zero's H616 host or a desktop, a logic analyser on the CAN bus or on PB8/PB9.

Pins and clock (the H723's hwtest 322 is the model): the boot log prints `CAN bridge on FDCAN1 (can, RX PB8 TX PB9, AF 9/9): FDCAN clock 25000000 Hz, controller off the bus until MODE start` (AF9: DS12556 Rev 8 Table 8, p. 80; expect 9/9) and no `CCU_CCFG.BCC reads 0 after the bypass write` warning. With a probe if one can be attached (the board shows no SWD header): `probe-rs read b32 0x4000A804 1` reads 0x00000044 or 0x00000040 (BCC bit 6 set, CDIV bits 19:16 zero; RM0433 Rev 9 p. 2581 gives the reset value 0x0000_0004, BCC = 0, which the firmware overwrites). Set can0 to 1 Mbit/s with ip link: the bit time on the analyser is 1 us with the sample point the kernel chose, the toolhead acknowledges the bridge's frames; again at 500 kbit/s (toolhead rebuilt for it), then back. Confirms the FDCAN kernel clock = HSE 25 MHz (FDCANSEL = 00, RM0433 p. 413; the board's crystal frequency is from the stock build options, UNVERIFIED on the board until hwtest 326), the transceiver active, and the Tx FIFO put index usable once INIT clears (no `no free Tx FIFO element: frame echoed unsent` warning).

Enumeration and binding on the H750's OTG_FS (the H723's hwtest 316 is the model, run the same steps): `lsusb -v -d 1d50:606f` shows interface 0 class 0xFF with bulk IN 0x81 / OUT 0x02 (64 B) and an IAD, then CDC (IAD, interfaces 1 and 2); gs_usb binds interface 0 with no udev rule on the Zero's host kernel; the CDC tty is usb-Kiseki_Kiseki_device_<id>-if01; can0 appears; the FDCAN stays off the bus until ip link up; MODE stop takes it off the bus; frames are 24 B with timestamps on a 6.1+ kernel; the host's sysfs ownership check accepts the board (manufacturer Kiseki, serial = the device id). HSI48 is trimmed from OTG2's SOF (crs_sync_from_otg_fs): enumeration on the gs_usb and CDC interfaces at once is a check of that too.

Implementation: ksk-px0s. Design: docs/can-bridge-proposal.md "As built: the H750 bridge (ksk-px0s)".
