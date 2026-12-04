---
# ksk-i1wb
title: 'Pressure advance change inside a run: continuous hand-over instead of the junction speed cap'
status: todo
type: task
priority: low
created_at: 2026-12-04T05:55:03Z
updated_at: 2026-12-04T05:55:03Z
parent: ksk-ppoi
---

ksk-9ubx hands the filament share from the old setting to the new one with a sharp cut and keeps the extruder's velocity step inside `instantaneous-velocity` with a junction speed limit at the change, so a mid-line change of K by 0.02 at 150 mm/s slows the toolhead to about 61 mm/s on the Ender fixture, and large changes (bowden-sized K, slow extruders) fall back to waiting for the queue. A continuous hand-over across the smoothing window would need higher-degree pieces in the epoch code and would remove most of that slow-down. See `docs/host-architecture.md`, "Settings".
