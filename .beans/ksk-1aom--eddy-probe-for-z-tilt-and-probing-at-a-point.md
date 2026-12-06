---
# ksk-1aom
title: Eddy probe for Z tilt and probing at a point
status: todo
type: feature
priority: normal
created_at: 2026-11-28T17:20:27Z
updated_at: 2026-12-06T22:10:45Z
blocked_by:
    - ksk-61mc
---

z-tilt refuses the eddy probe (endstop eddy-probe=) today. Eddy probing at a point could be a stationary reading through the calibrated map at a fixed height (no descent, much faster) or a triggered descent as for homing; decide, reuse the probe's own offset instead of probe-offset, and extend the simulator (its eddy height ignores the bed tilt model). Found by ksk-o3tw.


## Design (2026-12-06)

Absorbed by ksk-k2ic (docs/bed-probing-proposal.md): stationary readings at lift (PROPOSED, decision 1 there), the coil's own offset through BedProbe::Eddy; completed by slice b ksk-61mc. The simulator point is outdated: since ksk-lddy the coil reads Bed::gap, which follows bed_tilt and the Z motors' own positions at the z-tilt pivots; only the config refusal keeps an eddy printer from levelling.
