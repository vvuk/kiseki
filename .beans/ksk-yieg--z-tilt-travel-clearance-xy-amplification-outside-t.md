---
# ksk-yieg
title: 'Z tilt, switch probe: the correction move and the travel clearance unbounded outside the pivot triangle; the doubled tilt after a divergence'
status: todo
type: task
created_at: 2026-12-07T00:12:55Z
updated_at: 2026-12-07T12:00:00Z
parent: ksk-k2ic
---

**Narrowed (2026-12-07, ksk-ipvt and the fix round of its review).** On the eddy path the amplification outside the pivot triangle is now bounded for pivots as declared. The travels: the reading window's depth `D` now includes the level every correction leaves the bed at (its height over the pivots' centre, which is where the amplification shows: the corrections sum to zero), so with the travel guard on or off every Z tilt travel runs over a bed inside the window; with the guard on a bed that comes close anyway is a guard stop (slice 3; the clearance rule is dropped only where `guard-slope` covers the racking's slope: 0.56 % on the Trident eddy fixture, 1.13 % with the real Trident's limits). Z tilt's correction move, which the guard does not watch and where the amplification does matter (the review of slice 3 found a config that loaded and drove the nozzle 0.43 mm into the simulated bed): its own rule on the whole eddy path, guard on or off, `scan-height >= H + 1` with `H` the highest bed under the parked nozzle (the vertex method over that level, every nozzle point and the homing point's nozzle position; `kiseki-config` `ztilt::correction_clearance_problem`, also checked at run time; tests `travel_guard.rs` `z_tilt_correction_move_must_clear_the_bed_under_the_parked_nozzle`, `ztilt_eddy.rs` `the_correction_move_clears_the_bed_where_the_homing_point_is_far_from_the_pivots`; docs/eddy-travel-guard-proposal.md "The correction move").

What stays open here: (1) the switch probe, travels and correction move alike (the old rule alone, with the amplification gap below; no guard: ksk-rzdb, draft); the eddy rule's `ZTiltConfig::correction_height` is the bound to reuse for its correction move. (2) On either path, mis-declared pivots: the real bed then moves by another plane than the declared one (the doubled tilt after a diverging first correction); no config rule bounds that, the divergence check undoes it, and on the eddy path with the guard on a travel over such a bed within the guard's slope is a guard stop, with the guard off it is not.


**The correction move on the switch path (review 2 of ksk-ipvt, note 6).** The old rule alone does not bound it when the Z homing point or the parked point is far from the pivots' centre: the head waits at `lift` over a probe point while the Z motors move together, and every correction leaves the bed level at its height over the pivots' centre. By calculation, not run: the review's layout (pivots (50,0) (150,200) (250,0), Z homing and the points in the far corner around X290 Y290, `max-correction 2`) passes the old rule at 3 (3 >= 2 + 1), yet the level after a correction can stand 4.75 mm above the homing point's bed, so at a worst-case first-round tilt the nozzle would go about 1.6 mm (97 % of that tilt) to 1.75 mm into the bed. This was the eddy path on `main` before ksk-ipvt; the switch path has the same exposure today. The repo configs are not affected (their homing points are next to the pivots' centre). A loaded config can crash the nozzle, hence todo.

From the slice b review (bed-probe-b, note 5). The travel clearance rule `lift >= max(max-skew, max-total-correction) + 1` above Z 0 (`lift` for a switch probe, `probing { scan-height }` for the eddy probe since ksk-yrhe) (kiseki-config/src/ztilt.rs) assumes the bed moves relative to the homing point by at most the motor spread. Where the bed moves relative to the homing point at X/Y p: by sum_i (w_i(p) - w_i(home)) d_i (w = barycentric weights in the pivot triangle). That exceeds the motor spread when p or the homing point lies outside the pivot triangle.

Numbers (review): the Trident fixture is safe: every probe point, coil point and the homing point lie inside the triangle; amplification at most 0.43 at the coil points, 0.64 at the rear bed corners; travel is linear between points, so bounded by its endpoints. A config that loads can amplify: homing coil at (0, 300) and a point at (300, 0) gives 1.14. After a diverging first correction (swapped pivots) the tilt is about doubled; the travel to the next point at `lift` can then meet a bed up to 2D off, while the window guarantees only lift - D >= 0.5.

Shared by the switch and eddy paths (pre-existing). Not a small change: the rule would compute the racking clearance with the vertex method over the travel hull (points, coil points, homing point), and possibly require lift - 2D >= 0.5; both can refuse configs that load today (the user decides whether to tighten or document).

- [ ] bound the switch path's correction move: `lift >= H + 1` above the trigger position, `H` from `ZTiltConfig::correction_height` (the eddy rule's bound; homing point = the switch's nozzle X/Y + `probe-offset`), with config tests and the run-time check
- [ ] decide: tighten the rule (hull amplification, lift - 2D >= 0.5) or document the residual risk
- [ ] implement in kiseki-config/src/ztilt.rs with config tests
- [ ] docs/config.md "Z tilt"
