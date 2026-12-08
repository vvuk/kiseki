---
# ksk-2opu
title: 'hwtest 318: CAN bridge: flow control, bus faults, tick'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:56Z
updated_at: 2026-12-08T19:59:54Z
parent: ksk-r7oy
---

Toolhead unpowered (no ACK): TX FIFO full, ENOBUFS on the host; interface down (MODE reset by INIT then CCE, RM0468 Rev 3 p. 2508) empties the FIFO: on the next up nothing of the old session appears on the bus (analyser) and no stale echo arrives (no 'Unexpected unused echo id' in the kernel log); bus shorted: bus-off, recovery, frames pending at bus-off sent and echoed after it (no leaked slot: ENOBUFS clears), error frames in ip -details; host stops reading; Manta motion-tick lateness and RX losses under a saturated bus. Relayed stop latency through the bridge (toolhead sensor, Manta motors, via the host): the bridge adds a thread-mode hop (triggered-stops.md).

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.
