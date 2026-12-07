---
# ksk-dscn
title: 'Z tilt: coarse pre-levelling when the bed is beyond the eddy reading range'
status: todo
type: feature
priority: normal
created_at: 2026-12-07T02:02:41Z
updated_at: 2026-12-07T09:58:47Z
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

## To settle in a design pass

- [ ] "Farther than the coil can see" gives only a lower bound on the error at that point: a rule for a step that is sure not to overshoot (for example correct by the bound, re-measure, repeat, each step capped).
- [ ] A stop during travel gives a height at the stop X/Y, not at the configured point: the fit must use where it was measured.
- [ ] How many coarse steps before giving up, and what the refusal then says.
- [ ] Too few usable heights for a plane (fewer than three non-collinear): refuse as today.
- [ ] Whether the switch probe gets an equivalent (a descent that hits its floor gives a bound too).
- [ ] Simulator tests: beds beyond the window on the near side, the far side, both; mis-declared pivots during the coarse step.
