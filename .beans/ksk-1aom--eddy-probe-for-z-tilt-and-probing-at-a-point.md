---
# ksk-1aom
title: Eddy probe for Z tilt and probing at a point
status: completed
type: feature
priority: normal
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-12-06T23:45:04Z
blocked_by:
    - ksk-61mc
---

z-tilt refuses the eddy probe (endstop eddy-probe=) today. Eddy probing at a point could be a stationary reading through the calibrated map at a fixed height (no descent, much faster) or a triggered descent as for homing; decide, reuse the probe's own offset instead of probe-offset, and extend the simulator (its eddy height ignores the bed tilt model). Found by ksk-o3tw.


## Design (2026-12-06)

Absorbed by ksk-k2ic (docs/bed-probing-proposal.md): stationary readings at lift (PROPOSED, decision 1 there), the coil's own offset through BedProbe::Eddy; completed by slice b ksk-61mc. The simulator point is outdated: since ksk-lddy the coil reads Bed::gap, which follows bed_tilt and the Z motors' own positions at the z-tilt pivots; only the config refusal keeps an eddy printer from levelling.

## Summary of Changes

Completed by bed probing slices a (ksk-owpg: probe-at with the eddy probe, stationary readings, the coil's own offset) and b (ksk-61mc: Z_TILT_ADJUST with the eddy probe as the Z endstop, configs/sim/trident-eddy.kdl). The simulator point was already true (the coil reads Bed::gap since ksk-lddy); ztilt_eddy.rs converges_from_a_large_tilt proves it (a 0.75 mm spread levelled to 1.6 µm true gap spread). Hardware: hwtests 289 to 291.
