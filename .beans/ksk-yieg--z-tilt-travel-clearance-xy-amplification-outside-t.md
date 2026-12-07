---
# ksk-yieg
title: 'Z tilt travel clearance: X/Y amplification outside the pivot triangle and the doubled tilt after a divergence'
status: draft
type: task
created_at: 2026-12-07T00:12:55Z
updated_at: 2026-12-07T00:12:55Z
parent: ksk-k2ic
---

From the slice b review (bed-probe-b, note 5). The travel clearance rule `lift >= max(max-skew, max-total-correction) + 1` above Z 0 (`lift` for a switch probe, `probing { scan-height }` for the eddy probe since ksk-yrhe) (kiseki-config/src/ztilt.rs) assumes the bed moves relative to the homing point by at most the motor spread. Where the bed moves relative to the homing point at X/Y p: by sum_i (w_i(p) - w_i(home)) d_i (w = barycentric weights in the pivot triangle). That exceeds the motor spread when p or the homing point lies outside the pivot triangle.

Numbers (review): the Trident fixture is safe: every probe point, coil point and the homing point lie inside the triangle; amplification at most 0.43 at the coil points, 0.64 at the rear bed corners; travel is linear between points, so bounded by its endpoints. A config that loads can amplify: homing coil at (0, 300) and a point at (300, 0) gives 1.14. After a diverging first correction (swapped pivots) the tilt is about doubled; the travel to the next point at `lift` can then meet a bed up to 2D off, while the window guarantees only lift - D >= 0.5.

Shared by the switch and eddy paths (pre-existing). Not a small change: the rule would compute the racking clearance with the vertex method over the travel hull (points, coil points, homing point), and possibly require lift - 2D >= 0.5; both can refuse configs that load today (the user decides whether to tighten or document).

- [ ] decide: tighten the rule (hull amplification, lift - 2D >= 0.5) or document the residual risk
- [ ] implement in kiseki-config/src/ztilt.rs with config tests
- [ ] docs/config.md "Z tilt"
