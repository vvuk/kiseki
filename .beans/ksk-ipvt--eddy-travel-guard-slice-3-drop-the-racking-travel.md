---
# ksk-ipvt
title: 'Eddy travel guard slice 3: drop the racking travel clearance for the eddy path while the guard is on; narrow ksk-yieg to the switch path'
status: completed
type: task
priority: normal
created_at: 2026-12-07T04:19:16Z
updated_at: 2026-12-07T09:58:19Z
parent: ksk-qu3e
blocked_by:
    - ksk-3mdo
---

Slice 3 of docs/eddy-travel-guard-proposal.md (PROPOSED; user decision 8). kiseki-config ztilt.rs: the rule scan-height >= max(max-skew, max-total-correction) + 1 is skipped for an eddy Z endstop with the guard on (the reading window rule stays); config tests; config.md; bed-probing-proposal pointer; ksk-yieg narrowed to the switch path.

## Summary of Changes

Built on the simulator (branch eddy-guard-s3; handoff docs/handoff/ksk-ipvt.md).

- **Slice 3 (kiseki-config ztilt.rs):** with an eddy Z endstop and the travel guard on, Z tilt's travel clearance `scan-height >= max(max-skew, max-total-correction) + 1` is skipped where `guard-slope` covers the slope that racking gives the bed: racking / the pivots' narrowest width (`pivot_width`, `racking_slope_pct`, `ZTiltConfig::racking_slope_pct`). Conservative form: the guard does not cover every racking a config can allow (`max-skew 10` on the Trident pivots is 2.81 %). Where it does not cover, or with the guard off, the rule stays and its message says why and names the `guard-slope` that covers the racking, the racking `guard-slope` covers and the `scan-height` the rule needs. Switch probe unchanged. Analysis in the proposal's "As built: slice 3": Trident fixture 0.56 %, the real Trident's limits 1.13 %, the doubled tilt after a diverging first round 1.06 % / 2.12 %, all inside 2.5 %; a racking inside the config never trips the guard (window argument); one beyond it is a clean refusal, and Z tilt converges after hand levelling.
- **Slice 2 delta-review minors (kiseki-machine):** "raise Z first" advice where a stop did not lift Z (`xy_unhomed_text`, `GUARD_HOMING_UNHOMED_Z_LOW`); the blind lift before eddy Z homing's move counted before it runs; its refusal is `Refused` with "Z did not move" (a bare G28 then says every axis is unhomed); docs: the false-stop margin (Ender 0.355 mm), the descent speed wording, the blind-lift count across a daemon restart.
- Tests: kiseki-config travel_guard.rs (width/slope, covered, not covered with each remedy, off, switch, the real Trident's limits), config.rs z_tilt_with_the_eddy_probe updated; kiseki-machine ztilt_eddy.rs (convergence at scan-height 2, a clean stop on a bed racked beyond the config then convergence), eddy_guard.rs (G28 steps 2/3/3b, aborted blind lift), guard.rs unit test.
- Docs: proposal, config.md, user 03 and 06, bed-probing-proposal, host-architecture, eddy-probe, dev 12-status, AGENTS.md; sim fixture comment.
- hwtest 300 (ksk-37yz). ksk-yieg narrowed to the switch path and mis-declared pivots.
- **Review fix round 1:** the old clearance also bounded Z tilt's correction move (the toolhead parked at `scan-height` while the Z motors move together in one move; the guard does not watch it). Every correction leaves the bed level at its first height over the pivots' centre, which grows with the homing point's distance from that centre; a config the slice accepted put the nozzle 0.43 mm into the simulated bed. Now a rule on the whole eddy path (load time and run time): `scan-height >= H + 1`, `H` the highest bed under the parked nozzle over the `max-correction` polygon (`ZTiltConfig::correction_height`, `ztilt::correction_clearance_problem`), and `probe_depth` includes the level after a correction (reading window, guard rule, guard default). Fixture: lowest `scan-height` stays 1.94 (this rule alone 1.70); real Trident limits: 2.40 (was 5 with the old rule). Also: the bare-`G28` refusal advice says "home all axes (G28)", a `guard-slope` remedy names what the slope rule also needs at this `scan-height`. Tests in travel_guard.rs, ztilt_eddy.rs, eddy_guard.rs; docs corrected (proposal "The correction move", config.md, user 03, status, bed-probing-proposal, hwtest 300, ksk-yieg).
