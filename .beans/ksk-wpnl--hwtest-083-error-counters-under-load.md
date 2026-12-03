---
# ksk-wpnl
title: "hwtest 083: Error counters under load"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 83 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 83" or "#83" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** receive-overrun and throughput claims.
- **Do:** a print-like stream to the EBB36 extruder at the step-rate
  limit (#70) with full thermal reporting for 10 minutes (or `kiseki-device
  move` loops at that rate), with `candump` running. Also the `motion tick
  max cost` line, which now also carries `max entry lateness` (the
  largest delay of the motion tick's entry versus its expected time, in
  8 MHz device ticks; the FDCAN interrupt drain runs in a critical section
  and can delay SysTick) and `longest Device::handle` (the longest
  critical section of the receive task). Run it once idle and once under
  the load, and record both.
- **Expected:** `rx lost 0` (hardware FIFO), `rx gaps 0` (64-frame RAM
  buffer, framing), `tx timeouts 0`, TEC/REC 0 in the 10 s log line;
  record frames per second from candump and the bus load; host-side no
  framing loss counted. This is the gate before any CAN print: an overrun
  on a node frame stops a print (`SequenceGap`). The motion tick max cost
  is about the USB build's, but `max entry lateness` is NOT expected to be
  zero under load: it is bounded by the FDCAN interrupt drain (estimated
  20..90 us = 160..720 device ticks, unmeasured). Record the real value;
  anything near the 50 us tick period under load means step jitter and is
  the case for bean ksk-03gf (own handler without a critical section).
  `longest Device::handle` must stay well under 141 us (1128 device
  ticks).
