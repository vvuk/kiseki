---
# blt-1x5e
title: CAN firmware on a spare board
status: in-progress
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-28T00:57:55Z
parent: blt-njl3
---

Firmware for one of the spare CAN boards using the CAN framing codec; identify, clock sync and pin toggles over classic CAN at 1 Mbit/s.

- [x] Pick board, add board definition file (EBB36 CAN V1.2, boards/btt-ebb36-v1.2.board.kdl)
- [x] Firmware CAN link (built, not run on hardware: hardware tests 75-87)
- [ ] Cross-device pin toggle sync vs. the SKR board on the logic analyser



Note (user, 2026-11-27): classic CAN at 1 Mbit/s only. The STM32G0 peripheral is named FDCAN but is to be run in classic mode; CAN FD stays a later option (ksk-e9zl).

## Progress 2026-11-27 (branch canfw)

Built, not run on hardware. `KISEKI_BOARD=btt-ebb36-v1.2 cargo build --release`
(in fw/) gives the CAN image (FDCAN2 PB0/PB1, classic mode, HSE kernel clock,
1 Mbit/s: prescaler 1, 1+6+1 quanta, 87.5 %, SJW 1; 500 k / 250 k via
KISEKI_CAN_BITRATE, inexact rates fail the build). `KISEKI_LINK=usb` builds the
EBB36 for bench bring-up on USB-C. Glue in kiseki_fw_core::can_port (shared
with the simulator): one frame in flight, lowest id first, READ_ID rate limit,
outbox dropped while unassigned, 50 ms transmit timeout. Accept filters 0x7E0
and the node's host id in hardware. Overruns and bus-off logged; link loss
detected by the host-loss timer / heater deadline (fw-core test). TMC2209 UART
on PA15 as USART2 half duplex with TX/RX swapped. Flashing: ROM DFU or SWD
(fw/README.md); no bootloader entry (bean ksk-74tr). Sizes (flash text+data /
RAM data+bss): EBB36 CAN 80 944 / 11 220 B of 128 KiB / 144 KiB; EBB36 USB
81 308 / 12 164 B; SKR USB 90 552 / 28 416 B (was 90 440 / 28 400).
Remaining: the analyser sync test (hardware test 85) and every hardware test
75-87. Follow-ups: ksk-6rtt (transmit pipelining), ksk-xuez (counters on the
wire), ksk-74tr (CAN bootloader).
