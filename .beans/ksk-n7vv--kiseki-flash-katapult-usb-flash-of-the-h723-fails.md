---
# ksk-n7vv
title: 'kiseki-flash: Katapult USB flash of the H723 fails at block 1 (write timeout during the 128 KiB sector erase)'
status: completed
type: bug
priority: high
created_at: 2026-12-06T04:38:25Z
updated_at: 2026-12-06T05:01:27Z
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

## Findings (2026-12-05)

Katapult interface facts, from `protocol.md` (silent) and the minimum of its source (`src/flashcmd.c`, `src/stm32/flash.c`, commit `3b973a48`; facts only, recorded in `docs/katapult-interface.md` "Flash erase and resends"):

- A page/sector is erased inside the SEND_BLOCK of its first block, only if it is not blank; the reply comes after the erase; nothing is served meanwhile. On the H7 every 128 KiB sector: the Manta stalls at the first block of each sector holding data (up to three times in its window), not once. DS13313 Rev 5 Table 44 p. 122: 128 KiB sector erase 2 s typ / 4 s max at x8, 1.8/3.6 x16, 1.1/2.2 x32.
- An identical resend of a block already written is acknowledged and not written again (page-start block: only while the rest of the page is blank, which in-order sending guarantees). A different block over written data: error reply. Open question 5 answered for STM32.
- Second cause found while testing: serialport leaves the fd blocking, so a `write()` that has begun waits for the whole buffer however long the device does not read, past any timeout. A dead board could have hung the old client forever on a full buffer.

## Fix

- `client::transact`: a command ends on silence only when nothing acceptable came back for `Retry::stall_bound` = 10 s since its first send (`KError::Silent`, "no reply from Katapult to SEND_BLOCK for 10.0 s ..."); resends after timeouts spaced 0.5 s, 1 s, then 2 s, at most 8 sends, always the same frame/address; NACK, busy and error replies that use up the 8 sends still fail at once.
- `Port::send(bytes, wait)` returns `SendError::Timeout` (bootloader not reading) or `Link`; the client gives a send the rest of the bound; a blocked send is not a link failure.
- `RawPort`: non-blocking fd, every write with its own timeout (`env::send_bounded`).
- CAN (`NodePort`): sends never block on a busy node (frames are lost and resent); the same transact bound applies.
- Messages: the Writing failure names the block, its address and the reason; recovery text says "run the same command again with --port <node> --yes" (`--katapult-uuid <uuid> --yes` on CAN).
- Simulator: `SimKatapult::erase_stall` (unit, time; stalls on the first block of a non-blank unit), `SimKatapult::h723`, `SimPort` busy model (held or blocking writes), CAN node stall (`CanKatapult::clock`, frames lost while busy).

Hardware: verified only by re-running hwtest 271 (ksk-2iew), which this bean blocks.

## Summary of Changes

Review fix round: `RawPort::recv` maps an interrupted read to "nothing arrived" (Ctrl-C is counted, the flash stops between blocks; test `read_result_tests`); the simulated Katapult now models the real resend rules (identical resend acked and ignored, different bytes over written data gets the error reply, a unit start arriving after later blocks of its unit erases again and loses them, counted in `reerased`, asserted 0 in the H723, flow and CAN tests; test `the_sim_models_the_resend_rules`); `docs/user/03-flashing.md` says pauses are at sectors that held data, gives the CAN recovery and notes the 10 s bound is per command, not per run. Only the hwtest 271 re-run (ksk-2iew) remains.
