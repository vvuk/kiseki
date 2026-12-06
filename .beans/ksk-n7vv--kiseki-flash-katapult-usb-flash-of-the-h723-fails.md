---
# ksk-n7vv
title: 'kiseki-flash: Katapult USB flash of the H723 fails at block 1 (write timeout during the 128 KiB sector erase)'
status: todo
type: bug
priority: high
created_at: 2026-12-06T04:38:25Z
updated_at: 2026-12-06T04:41:56Z
parent: ksk-ucrl
---

Seen in hwtest 271 (ksk-2iew), 2026-12-05, Manta M8P V2.0 (STM32H723ZE) waiting in Katapult (v0.0.1-96-gbc1ecea, block 64, app 0x08020000), image trident-manta-ebb36-main.elf build hash 0xa01fda16e08d4444 (h7-adc12 7fbd67e5), command on bigfoot:

    kiseki-fwbuild configs/printers/trident-manta-ebb36.kdl --device main --flash --elf fw/trident-manta-ebb36-main.elf --port /dev/serial/by-path/platform-1000480000.usb-usb-0:1.4:1.0 --yes

CONNECT and the read-back check passed (old image vector table stack 0x24020000, reset 0x08020009), then:

    error: flash failed at block 1 of 2157 (link: Operation timed out): main holds a PARTIAL image and waits in Katapult

after 1.8 s wall in all. The board stays in Katapult (1d50:6177 still enumerates), bootloader intact, application area partly erased.

Likely cause (from the code, not proven on the wire): the first SEND_BLOCK makes Katapult erase the H7's first 128 KiB sector, which takes 1.1 to 4 s (DS13313 Rev 5 Table 44 p. ~122: tERASE 128 KB, x8 2 s typ 4 s max, x16 1.8/3.6, x32 1.1/2.2); the CPU executes from the same flash bank so USB is not served. The client waits only Retry::reply_timeout = 500 ms (crates/kiseki-flash/src/katapult/client.rs:69), then sends the filler and the resend via RawPort::send = write_all (crates/kiseki-flash/src/env.rs:664) with whatever timeout the last recv set (the remaining wait, as low as 1 ms; 10 ms at open). The device NAKs the OUT transfer during the erase, the write times out, and write_all's TimedOut becomes KError::Link, which aborts the flash instead of being retried. Every H723 board through Katapult over USB is affected (Manta; also the Octopus H723). The G0B1 (2 KiB pages, ~ms erase) never showed it. The CAN path may have the same 500 ms limit against a 128 KiB-sector chip (not used: the EBB36 is a G0B1).

Fix direction (for the implementer): a reply and write wait that covers the chip's worst sector erase (at least 4 s for the first block of each H7 sector, or for every block), and a write timeout in RawPort::send that is set explicitly and treated like a reply timeout, not a link failure. A sim test with a 4 s erase delay at each 128 KiB boundary.

Blocks hwtest 271 (ksk-2iew) and 272 (ksk-53ib).
