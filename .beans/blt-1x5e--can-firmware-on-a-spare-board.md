---
# blt-1x5e
title: CAN firmware on a spare board
status: completed
type: task
priority: normal
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-12-02T12:00:00Z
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



### Fix round 2026-11-27 (review REVIEW-canfw.md)
- 1 Mbit/s sample point 75 % (1+5+2, SJW 2, 9803 ppm); per-rate CiA 301 rule (75/80/87.5 %); README ip-link line sets sample-point.
- Twin claim corrected (equal key + nonce are indistinguishable; bean ksk-49sm measures the entropy).
- RX: embassy buffered FDCAN, ISR (P1, below SysTick) drains into 64 frames; rx_lost + rx_gaps counted.
- ASSIGN of another id while assigned = forgotten then assigned (fw-core + sim tests); stale held datagram dropped by a session generation.
- Dead-link test feeds discovery traffic; TX poll every frame time while error active; cancel waits for TXBRP to clear.
- Katapult assumed on every board (user 2026-11-27): board files katapult (G0B1 0x2000, F4 0x8000, H723 0x20000), hashes re-pinned; kiseki-cli bootloader over CAN; hardware tests 88/89; heating gated on #45 everywhere.
- Still owed: hardware tests 75-89.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 050 (ksk-9xbc, todo)
- hwtest 075 (ksk-zqxa, todo)
- hwtest 076 (ksk-2tm4, todo)
- hwtest 077 (ksk-v15q, todo)
- hwtest 078 (ksk-a7md, todo)
- hwtest 079 (ksk-f3gb, todo)
- hwtest 080 (ksk-fdev, todo)
- hwtest 081 (ksk-xp3e, todo)
- hwtest 082 (ksk-oef8, todo)
- hwtest 083 (ksk-wpnl, todo)
- hwtest 084 (ksk-jy7w, todo)
- hwtest 085 (ksk-rvsd, todo)
- hwtest 086 (ksk-yov4, todo)
- hwtest 087 (ksk-tuhp, todo)
- hwtest 088 (ksk-3gvg, todo)
- hwtest 089 (ksk-ficf, todo)
