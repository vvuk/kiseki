---
# ksk-i1va
title: 'hwtest 283: Octopus H723: DMA-timed socket line on the analyser'
status: todo
type: task
priority: normal
created_at: 2026-12-06T22:35:07Z
updated_at: 2026-12-06T22:35:17Z
parent: ksk-8oub
blocked_by:
    - ksk-sh90
---

Hardware test 283 (references like "test 283" or "#283" mean this bean).

Implementation: ksk-exc3

- [ ] **Closes:** the timer-paced DMA socket line on the Octopus H723 (docs/tmc2209.md "Socket lines": transmit by TIM7 + DMA2 to BSRR, capture by TIM6 + DMA2 from IDR, the release vs the reply at SENDDELAY 2 and at the reset SENDDELAY 0, the DMA error flags, decoding). Replaces the timing parts of 124 (scrapped).
- **Equipment:** Octopus V1.1 H723, a TMC2209 module in socket 0 in UART mode with motor power on, logic analyser.
- **Do:** analyser on PC4 (MOTOR0 line). (a) `$DEVICE driver read 0 IOIN` 1000 times while idle; (b) `$DEVICE driver write` of a harmless register (e.g. TPOWERDOWN, re-read) 100 times; (c) measure from the end of our last stop bit to the line release (MCU stops driving: the level drops to the pull-up's slow edge if the module is removed, or see the reply start) and to the module's reply start; note whether the transmit count reaches 0 at the trailing word's write or its preload (release at the end or the start of the trailing high: either is harmless, the line stays high); (d) the reset-SENDDELAY case: power-cycle the motor supply (module back at SENDDELAY 0, 69 us), then run `$DEVICE driver read 0 GSTAT` 200 times without a setup in between (each read leaves SENDDELAY at 0), with CAN traffic running on the Octopus's CAN link (e.g. a second device streaming, or `kiseki-device` requests in a loop) so FDCAN interrupts land during the transmit phase; measure on the analyser the margin from the release to the reply's start bit, and look for an overlap (MCU high against the module's low: a mid-level or a late, rounded falling edge). Also check the DMA error flags never fail a clean read: a read that fails `Bus` with the line correct on the analyser points at FEIF (debug log "DMA error").
- **Expected:** (a) bits 8.68 us +- 0.2 us from each start edge, no gaps inside a datagram (DMA-paced: bytes back to back), no `Bus`/`NoReply`/`BadCrc` over 1000 reads; (b) all writes read back; (c) release within 50 us of our last stop bit, before the reply's start bit (no overlap: no level fight visible), reply start 24 bit times (208 us) after our stop bit at SENDDELAY 2; (d) reply start 8 bit times (69 us) after our stop bit; most reads succeed; a read whose release came 69 us or more late fails (`Bus`, `BadEcho`, `NoReply`, `BadCrc` or `BadReply`) and never returns a value other than GSTAT's; record how many of 200 failed and the largest release delay seen. If overlaps are common, raise it (bean ksk-jmxg: open-drain drive). Boot log names TIM7 1736 / TIM6 109 ticks at 200 MHz.
