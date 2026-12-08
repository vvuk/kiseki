---
# ksk-dscn
title: 'Z tilt: coarse steps for beds needing more than max-correction within the limits (both probe kinds)'
status: completed
type: feature
priority: normal
created_at: 2026-12-07T02:02:41Z
updated_at: 2026-12-08T00:28:46Z
parent: ksk-ppoi
blocked_by:
    - ksk-qu3e
---

Idea from the user, 2026-12-06; builds on the guarded travel (blocking bean).

Today a bed tilted beyond the eddy reading window makes Z_TILT_ADJUST refuse
with "level it by hand first". With the coil watched during travel the host
has more than that: wherever the travel stopped early (bed too close) or a
point read far, it still has a height, or a bound on one, at a known X/Y.
Together with the homing point (bed height 0 there by definition) and any
points that did read in range, that gives a rough plane.

## The idea

- From those heights, fit a coarse plane and apply a capped coarse
  correction (same per-motor move and `offset_mm` folding as a normal
  round), home Z again (reference shifted by the predicted bed shift, as
  after any correction), then start the normal rounds.
- Every existing cap applies unchanged: `max-correction` per round,
  `max-total-correction`, `max-skew`, divergence with undo, unknown racking
  after a fault.

## Design (2026-12-07)

`docs/ztilt-coarse-level-proposal.md`, DECIDED by the user 2026-12-07 (all seven as recommended);
handoff `docs/handoff/ksk-dscn-design.md`. Finding: with `max-skew` the
caps keep every bed Z tilt may correct inside what a normal pass reads on
every repo config (Trident geometry: `D_cap` 0.85 / 1.70 mm against 2 mm
readable), so the feature is coarse steps for a need over
`max-correction` within the caps, for both probe kinds; beds beyond the
reading range stay refusals (the survey for them is a draft slice).
Slices: ksk-kejx (slice 1, todo), ksk-zfc3 (slice 2, draft, deferred:
not chosen, decision 1 (a)).

## To settle in a design pass (each settled as PROPOSED in the design)

- [x] "Farther than the coil can see" gives only a lower bound on the error at that point: a rule for a step that is sure not to overshoot (for example correct by the bound, re-measure, repeat, each step capped).
- [x] A stop during travel gives a height at the stop X/Y, not at the configured point: the fit must use where it was measured.
- [x] How many coarse steps before giving up, and what the refusal then says.
- [x] Too few usable heights for a plane (fewer than three non-collinear): refuse as today.
- [x] Whether the switch probe gets an equivalent (a descent that hits its floor gives a bound too).
- [x] (proposal sections 2, 3, 9, 10) Simulator tests: beds beyond the window on the near side, the far side, both; mis-declared pivots during the coarse step.

## Summary of Changes

Design (docs/ztilt-coarse-level-proposal.md, decided by the user 2026-12-07, decisions.md 'Probing') and slice 1 (ksk-kejx) built on the simulator: Z tilt coarse steps for a need over max-correction within max-total-correction and max-skew, both probe kinds, on by default (coarse #false). Every cap in the coarse phase, the step limit included, undoes the steps with Z homed. Hardware: hwtest 313 (ksk-er81) and 314 (ksk-ndsg) on the Trident. The eddy survey (ksk-zfc3, deferred) moved to ksk-ppoi; follow-ups ksk-xv46, ksk-2o7c (drafts).
