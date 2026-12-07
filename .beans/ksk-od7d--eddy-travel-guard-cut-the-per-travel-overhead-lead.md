---
# ksk-od7d
title: 'Eddy travel guard: cut the per-travel overhead (lead, post-move clock samples)'
status: todo
type: task
priority: normal
created_at: 2026-12-07T04:44:44Z
updated_at: 2026-12-07T10:25:40Z
parent: ksk-ppoi
---

Found building ksk-3mdo (slice 1). A guarded travel costs 105 ms more than the plain move in the simulator (Trident eddy fixture, tests/eddy_guard.rs guarded_travel_cost): mostly TriggeredMove's 100 ms lead before the stream start, plus the 50 ms settle after the planned end overlapping the travel and 8 post-move clock samples per device. A 5x5 mesh pays about 2.6 s, Z tilt about 0.3 s per round. Ideas (optimisation, not needed for correctness): a lead sized from start_lead (3 x requests x RTT + 20 ms; 3 segments per motor) instead of the fixed 100 ms for guarded travels; skip the post-move clock samples when nothing triggered (about 30 ms, docs/eddy-travel-guard-proposal.md 'Costs'). Measure before and after with guarded_travel_cost.

From ksk-qu3e (eddy travel guard; slices 1-3 built, completed 2026-12-07): moved here so completing that bean does not hide it.
