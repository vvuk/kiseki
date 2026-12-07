---
# ksk-kejx
title: 'Z tilt coarse slice 1: coarse steps for a need over max-correction within the caps (both probe kinds)'
status: completed
type: task
priority: normal
created_at: 2026-12-07T18:02:15Z
updated_at: 2026-12-07T22:52:21Z
parent: ksk-dscn
---

Design: docs/ztilt-coarse-level-proposal.md (sections 2-8, 10-12), decided by the user 2026-12-07 (all as recommended): 1 (a) coarse steps from today's pass only, no survey; 2 (a) steps of at most max-correction in the plane's direction, at most ceil(T/m)+1, whole need checked against max-total-correction and max-skew first; 3 (a) on by default, z-tilt { coarse #false } to turn off; 4 (a) park the nozzle over the pivots' centre at max(travel height, b(G) + rise + 1); 5 (a) prediction check after each step (residual > 25 % of the step + 2 sample-tolerance: undo, pivot message); 6 (a) re-home Z with the shifted reference, then today's procedure from a fresh round 0; 7 (a) both probe kinds in this slice.

- [x] kiseki-config: D_cap (ZTiltConfig::cap_depth: max_probe_depth over the polygon |c_i| <= max-total-correction, spread <= max-skew), brute-force test (3 and 4 pivots); load note where a bed within the caps lies beyond what a pass reads; G (pivots' centre) reachable by the nozzle else coarse off with the reason; z-tilt { coarse #false }
- [x] kiseki-machine ztilt.rs: up-front caps with the full need (max-total-correction, max-skew incl. zt_skew) and per-screw turns in the refusal; scaled step alpha = min(1, m / max|c|); parking over G at max(travel height, b(G) + rise + 1) for steps and their undo; prediction check (residual > 0.25 max|c'| + 2 sample-tolerance: undo, pivot message); step cap ceil(T/m)+1; hand-over: home_shift + re-home Z, then today's rounds from a fresh round 0 (total carries over)
- [x] ZTiltEvent::CoarseCorrected and its console line (kiseki-gcode)
- [x] tests of the proposal's section 8 (eddy fixture and switch Trident, plain and real limits), virtual time
- [x] docs: host-architecture Z tilt, config.md Z tilt, user guide 3 and 6, dev 12-status, proposal 'As built'
- [x] hwtest beans under ksk-jnvq (proposal section 11: Trident switch coarse levelling; swapped pivots undo)

Hardware tests: hwtest 313 (ksk-er81, coarse levelling on the Trident with the switch probe), hwtest 314 (ksk-ndsg, swapped pivots caught and undone). Deferred: ksk-xv46 (the 50 mm/s eddy travel after a step, an optimisation).

## Summary of Changes

- kiseki-config: `z-tilt { coarse #false }` (default on); `ZTiltConfig::{coarse_off, cap_note, cap_depth}` and the free `cap_depth` (a generalised vertex search, `max_depth`); coarse off with the reason when the nozzle cannot reach the pivots' centre; a load note in the config's description where a bed within the caps can lie beyond one pass's reach (eddy window/guard, switch descent floor; no repo config); tests `tests/ztilt_coarse.rs` (brute force over the gradient for 3 and 4 pivots, the proposal's table 0.85/1.70, coarse #false, G out of reach, the note, every repo config).
- kiseki-machine: `z_tilt_rounds` rebuilt on a `Run` state (`total` for the caps, `phase` since the last Z homing for undo and re-homing): up-front caps with the whole need and the screw turns (`zt_caps`); coarse steps `alpha c` with the step cap; parking over the pivots' centre, up first then across (`zt_park`, `zt_park_z`, `Run::bed_g`); the prediction check (`CoarseChecked`); the hand-over re-homing (`zt_rehome`, shared with the final one) and a fresh round 0; an undo after the hand-over undoes the phase only and lists the coarse corrections that stay; eddy travels at most 50 mm/s after a step until the hand-over (`zt_speed`) so a guard stop keeps X/Y homed for the undo (not in the proposal: found by the swapped-pivot test). `probe_travel` factored out of `measure_bed_run` (with `up_to`), `measure_bed_with` (speed override). Events `CoarseCorrected`, `CoarseChecked`, `CoarseHandover`, `Probed::coarse_step`; `ZTiltReport::coarse_steps`. Sim: the nozzle-gap tracker runs without an eddy probe too. Tests `tests/ztilt_coarse.rs` (13); the two older beyond-max-correction tests now use `coarse #false`.
- kiseki-gcode: console lines for the new events and the report; test `trident_z_tilt_coarse_step_on_the_console`.
- Docs: proposal status and "As built: slice 1", config.md, host-architecture.md, user guide 03, 06, 11, dev 12-status, bed-probing-proposal pointer, AGENTS.md row. Handoff docs/handoff/ksk-kejx.md.
