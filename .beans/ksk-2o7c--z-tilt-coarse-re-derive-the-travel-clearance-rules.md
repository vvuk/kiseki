---
# ksk-2o7c
title: 'Z tilt coarse: re-derive the travel clearance rules for coarse starts (switch probe, eddy with the guard off)'
status: draft
type: task
created_at: 2026-12-07T23:12:15Z
updated_at: 2026-12-07T23:12:15Z
parent: ksk-dscn
---

Review note 6 of ksk-kejx (docs/handoff/ksk-kejx-review.md). The load rule lift - reference >= rack + LIFT_MARGIN (crates/kiseki-config/src/ztilt.rs, where the guard does not cover the racking: the switch probe, the eddy probe with the guard off) was derived for a run starting within max-correction. With coarse steps a run starts from a bed up to D_cap off, and one wrong step (mis-declared pivots) can add up to max-correction before the check catches it. Measured on the switch Trident (real limits, lift 5, left/right swapped, twelve directions at 98 % of the caps): the highest bed at a probe point in any pass 2.44 mm, so >= 2.56 mm clear. Do: derive the bound (D_cap + one wrong step of m, extrapolated to the points) in the proposal and either extend the load check or record why max-skew already bounds it. Also: a switch probe hanging below the nozzle (non-zero trigger position or probe-offset) is not covered by the Z_park bound.
