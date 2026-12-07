---
# ksk-kejx
title: 'Z tilt coarse slice 1: coarse steps for a need over max-correction within the caps (both probe kinds)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-07T18:02:15Z
updated_at: 2026-12-07T22:28:55Z
parent: ksk-dscn
---

Design: docs/ztilt-coarse-level-proposal.md (sections 2-8, 10-12), decided by the user 2026-12-07 (all as recommended): 1 (a) coarse steps from today's pass only, no survey; 2 (a) steps of at most max-correction in the plane's direction, at most ceil(T/m)+1, whole need checked against max-total-correction and max-skew first; 3 (a) on by default, z-tilt { coarse #false } to turn off; 4 (a) park the nozzle over the pivots' centre at max(travel height, b(G) + rise + 1); 5 (a) prediction check after each step (residual > 25 % of the step + 2 sample-tolerance: undo, pivot message); 6 (a) re-home Z with the shifted reference, then today's procedure from a fresh round 0; 7 (a) both probe kinds in this slice.

- [ ] kiseki-config: D_cap (ZTiltConfig::cap_depth: max_probe_depth over the polygon |c_i| <= max-total-correction, spread <= max-skew), brute-force test (3 and 4 pivots); load note where a bed within the caps lies beyond what a pass reads; G (pivots' centre) reachable by the nozzle else coarse off with the reason; z-tilt { coarse #false }
- [ ] kiseki-machine ztilt.rs: up-front caps with the full need (max-total-correction, max-skew incl. zt_skew) and per-screw turns in the refusal; scaled step alpha = min(1, m / max|c|); parking over G at max(travel height, b(G) + rise + 1) for steps and their undo; prediction check (residual > 0.25 max|c'| + 2 sample-tolerance: undo, pivot message); step cap ceil(T/m)+1; hand-over: home_shift + re-home Z, then today's rounds from a fresh round 0 (total carries over)
- [ ] ZTiltEvent::CoarseCorrected and its console line (kiseki-gcode)
- [ ] tests of the proposal's section 8 (eddy fixture and switch Trident, plain and real limits), virtual time
- [ ] docs: host-architecture Z tilt, config.md Z tilt, user guide 3 and 6, dev 12-status, proposal 'As built'
- [ ] hwtest beans under ksk-jnvq (proposal section 11: Trident switch coarse levelling; swapped pivots undo)
