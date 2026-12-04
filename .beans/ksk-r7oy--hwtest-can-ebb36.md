---
# ksk-r7oy
title: "hwtest: CAN / EBB36"
status: todo
type: epic
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware tests of this area, one hwtest bean each (`beans list -S hwtest`). Common setup: `docs/hardware-test-queue.md`.

## From the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"

Firmware: `cargo build-fw btt-ebb36-v1.2 --board`
(CAN, 1 Mbit/s, Katapult at `0x2000`; `--config-node 'bootloader "none"'` for an
image flashed over ROM DFU at `0x0800_0000`); `--config-node 'link "usb"'` for the USB-C bench image;
`--config-node 'firmware { status-pin "PB9" }'` keeps SWD/RTT usable (the board LED is on SWDIO).
Host: a USB-CAN adapter (or CAN bridge mainboard) as `can0`, set up as in
`fw/README.md` "CAN link"; `kiseki-device` (and `kiseki-printer` for daemon steps) built on Linux (SocketCAN always built in);
`candump -e can0` in a second terminal. Beans: blt-1x5e, ksk-11xe.
