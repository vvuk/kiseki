---
# ksk-zwcc
title: 'hwtest 317: CAN bridge: EBB36 session through the Manta'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:55Z
updated_at: 2026-12-08T19:59:53Z
parent: ksk-r7oy
---

Bring-up, discovery and a print in air with the EBB36 through the bridge; frame and overflow counters; echo and RX timestamps present; toolhead clock uncertainty compared with the candleLight figures (ksk-23tv), with the bridge's thread-mode hop as a new jitter source. Throughput: sustained host-to-toolhead frames/s through the bridge against the candleLight (echo on transmit with the kernel's 10 slots; each echo waits for the bus plus a USB round trip through the FE1.1S).

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.
