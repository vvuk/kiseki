---
# ksk-g79n
title: Cubic refit / longer segments for dense short moves (CAN budget)
status: completed
type: task
priority: normal
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-12-01T05:19:02Z
parent: ksk-ppoi
---

Measured (ksk-59s5): 0.05 mm arcs at 150 mm/s give ~1 E segment per move, ~9000 classic CAN frames/s incl. acks: CAN does not keep up at merge tolerance 0 (60% at 0.25 µstep). Options: cubic refit per commit batch with an error budget, fewer acks (ack every n segments), CAN FD. Also raises the host stall margin.

## Note (2026-11-27)

Exact and tolerance merging plus the link-throughput velocity limit landed (user decision; host-architecture.md "Segment rate and link budget"): dense arcs now 1.4 % of 1 Mbit/s. Fewer acks / cubic refit remain open.


## Summary of Changes

Built under ksk-s9ay (user decision 2026-11-30): a cubic is tried inside the existing merge wherever no quadratic covers the open segment and the next piece, within the merge tolerance (no separate error budget, same bound as merging); after shaping; docs/motion.md 'Cubic fit of dense stretches'. Fewer acks and CAN FD stay out of scope.
