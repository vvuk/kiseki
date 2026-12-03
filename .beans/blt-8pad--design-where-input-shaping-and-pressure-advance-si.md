---
# blt-8pad
title: 'Design: where input shaping and pressure advance sit relative to segment fitting'
status: completed
type: task
priority: low
created_at: 2026-11-26T07:42:49Z
updated_at: 2026-12-03T07:08:03Z
---

Prior art (docs/prior-art.md): Prunt shapes sampled axis positions on host before the motor transform. Kiseki sends per-motor polynomials, so shaping/PA must be applied before fitting segments. Choose analytic (sum of shifted polynomials) vs sample-and-refit, and the error budget, when designing the host planner.

## Note (2026-11-27)

Proposal written: docs/motion-shaping-proposal.md (host transform stage between lookahead and segment generation; exact where sparse, cubic refit where dense; device-side rejected). Awaiting the user decision; implementation beans ksk-jwq2 (shaping), ksk-l9rq (PA).


## Decision (user, 2026-11-27)

Option A: input shaping and pressure advance are done on the HOST, as a transform stage between lookahead and segment generation; devices keep executing plain segments and the host keeps its bit-exact position mirror. Build after the first real print. Homing and probing moves stay unshaped. Shaped trapezoids remain piecewise constant-acceleration (more pieces); smoothed pressure advance is piecewise cubic, which the wire supports; refit with cubic segments where moves are dense. Watch extruder traffic on CAN under the merging work (exact merge for E/Z, tolerance merge on CAN, link-capacity limit). Follow-ups: accelerometer streaming from the toolhead for shaper calibration (not yet on the roadmap). See docs/motion-shaping-proposal.md (on the motion branch until it lands).


## Summary of Changes
Closed in the stale-bean review 2026-12-02 (user approved): the work is done; remaining items are hardware tests (hwtest beans) or split elsewhere (ksk-e8bj's vcan test -> ksk-wfxv; ksk-dxqj sensor-only -> ksk-2qdz; ksk-qec4 slice 5 -> ksk-64cy; ksk-z4ke done by ksk-aqh1).
