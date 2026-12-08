---
# ksk-zwcc
title: 'hwtest 317: CAN bridge: EBB36 session through the Manta'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:55Z
updated_at: 2026-12-08T22:43:57Z
parent: ksk-r7oy
---

Bring-up, discovery and a print in air with the EBB36 through the bridge; frame and overflow counters; echo and RX timestamps present; toolhead clock uncertainty compared with the candleLight figures (ksk-23tv), with the bridge's thread-mode hop as a new jitter source. Throughput: sustained host-to-toolhead frames/s through the bridge against the candleLight (echo on transmit with the kernel's 10 slots; each echo waits for the bus plus a USB round trip through the FE1.1S).

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.

Fix round (ksk-dkgu review finding 5): timestamp correctness, not just presence. (a) With `candump -t a -H can0` (hardware timestamps) record the toolhead's keepalive frames for at least 1 s (more than 15 wraps of the 65.536 ms TIM3 counter): the timestamps are monotonic and their deltas equal the keepalive period within a few us, with no jump at the wraps. (b) Send a frame with `cansend` while `candump -t a -H -x can0` runs with echoes shown: the echo's hardware timestamp lies between the host send time and the echo's arrival (converted to the same base by the first frames' offset), and a second adapter (candleLight) on the bus receives the same frame with an RX timestamp whose difference to the bridge's TX timestamp is constant (within a few us) over a run of frames at a known interval (cangen -g 10).
