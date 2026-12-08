---
# ksk-2opu
title: 'hwtest 318: CAN bridge: flow control, bus faults, tick'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:56Z
updated_at: 2026-12-08T22:43:57Z
parent: ksk-r7oy
---

Toolhead unpowered (no ACK): TX FIFO full, ENOBUFS on the host; interface down (MODE reset by INIT then CCE, RM0468 Rev 3 p. 2508) empties the FIFO: on the next up nothing of the old session appears on the bus (analyser) and no stale echo arrives (no 'Unexpected unused echo id' in the kernel log); bus shorted: bus-off, recovery, frames pending at bus-off sent and echoed after it (no leaked slot: ENOBUFS clears), error frames in ip -details; host stops reading; Manta motion-tick lateness and RX losses under a saturated bus. Relayed stop latency through the bridge (toolhead sensor, Manta motors, via the host): the bridge adds a thread-mode hop (triggered-stops.md).

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.


As built (ksk-dkgu): the interrupt's worst case is a reasoned bound, UNMEASURED (can_bridge.rs module docs: up to 32 Rx elements and 16 Tx events per entry, about 100 instructions and 7 APB1 accesses each, preemptible by the motion tick except inside the AtomicWaker wakes). Read the supervisor's tick-lateness line under a saturated bus with and without the bridge active. A MODE reset with an IN transfer armed logs `CAN bridge: MODE reset aborted the transfer armed on IN endpoint 1`; the counters line every 10 s (`tx queued ... sent ... refused ... rx ... lost ... tx events lost ... bus-off recoveries`) must show tx events lost 0. Bus-off recovery: by the interrupt, or by the 10 ms status poll if the interrupt saw it before the channel counted as started; the counter shows each.

Fix round (ksk-dkgu review finding 1): the interrupt bound is about 1.5 us per element, about 70 us for a full 48-element entry (estimate, UNMEASURED). A frame goes to the Tx FIFO put index only when its TXBRP bit is clear; otherwise the OUT task does not read the next host frame. Under a back-to-back burst from the host (cangen -g 0 or a flood of the toolhead link) the log must never show `CAN bridge: no free Tx FIFO element: frame echoed unsent`, the counters line must keep `unsent 0`, and no kernel echo slot leaks (after the burst, `ip -s link show can0` shows no stuck TX and a further send does not fail with ENOBUFS).
