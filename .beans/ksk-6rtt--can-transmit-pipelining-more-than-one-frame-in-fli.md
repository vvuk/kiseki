---
# ksk-6rtt
title: CAN transmit pipelining (more than one frame in flight)
status: todo
type: task
created_at: 2026-11-28T00:57:38Z
updated_at: 2026-11-28T00:57:38Z
---

fw/kiseki-fw-stm32/src/can_link.rs keeps one frame in flight and polls TXBRP for completion (first after one frame time, then 50 us .. 1 ms) because the FDCAN queue mode sends same-id buffers in buffer-index order (RM0444), which would reorder fragments. Cost: an idle gap per frame. Optimisation (measure first, hardware test #83): completion via the TC interrupt (custom waker; embassy's CanTx has no flush), and up to one pending frame per id (node / discovery / identity in different buffers). Also consider draining the RX FIFOs in the interrupt (3 frames per FIFO only) if #83 shows overruns; embassy's BufferedCan drops silently on a full software queue, so it would need counting.
