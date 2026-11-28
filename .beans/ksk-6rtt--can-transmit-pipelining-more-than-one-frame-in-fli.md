---
# ksk-6rtt
title: CAN transmit pipelining (more than one frame in flight)
status: todo
type: task
priority: normal
created_at: 2026-11-28T00:57:38Z
updated_at: 2026-11-28T01:25:07Z
---

fw/kiseki-fw-stm32/src/can_link.rs keeps one frame in flight and polls TXBRP for completion (every frame time while error active, growing to 1 ms only while error passive) because the FDCAN queue mode sends same-id buffers in buffer-index order (RM0444), which would reorder fragments. Cost: an idle gap per frame. Optimisation (measure first, hardware test #83): completion via the TC interrupt (custom waker; embassy's buffered mode has no completion wake-up), and up to one pending frame per id (node / discovery / identity in different buffers).

RX side: **done** in the canfw fix round (2026-11-27): embassy's buffered FDCAN mode drains both hardware FIFOs in the FDCAN interrupt (priority P1, below SysTick) into a 64-frame RAM channel (sizing in can_link.rs: 21.3 frames/ms x 2 ms); embassy drops silently when that channel is full, so loss is counted by the framing (`rx_gaps`) next to the hardware FIFO overrun counter (`rx_lost`). Remaining here: TX only.
