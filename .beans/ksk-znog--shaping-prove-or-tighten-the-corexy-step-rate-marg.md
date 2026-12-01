---
# ksk-znog
title: 'Shaping: path-aware limits instead of global caps; corner floor with shaping'
status: todo
type: task
priority: normal
created_at: 2026-11-30T21:16:44Z
updated_at: 2026-12-01T05:19:02Z
parent: ksk-ppoi
---

The CoreXY step-rate bound is proven and enforced since the ksk-flk6 fix round (per-axis velocity caps under two different shapers; extruder reserves under pressure advance; docs/host-architecture.md "Limits: the proofs"). What is left here, both optimisations:

- The bounds use global constants (axis caps for the whole machine; one filament acceleration R and one junction step J for the extruder). Tracking what the moves inside the shaper/advance window really do would give speed back: axis-aligned CoreXY moves above half the belt step limit, retractions (Ender example at K 0.05: 35.2 of 40 mm/s), the extruder junction step into short moves.
- The link-limit corner floor (CORNER_SEGMENTS) is not scaled by the impulse count; the queued-time guarantee held on the simulator prints. Revisit with hardware numbers (hardware test #176).


## Note (2026-11-30, ksk-s9ay)

With the cubic fit and the corner tolerance tied to the merge tolerance, shaped corners mostly need no extra segments: on the Sovol-class simulator jobs with mzv segments fell 15 to 26 % and every shaped run kept 100 ms queued, so the corner floor stays unscaled. The path-aware limits item remains.
