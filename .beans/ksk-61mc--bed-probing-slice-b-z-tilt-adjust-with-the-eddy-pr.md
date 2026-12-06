---
# ksk-61mc
title: 'Bed probing slice b: Z_TILT_ADJUST with the eddy probe, simulated three-Z eddy printer'
status: completed
type: task
priority: normal
created_at: 2026-12-06T22:10:12Z
updated_at: 2026-12-07T00:19:22Z
parent: ksk-k2ic
blocked_by:
    - ksk-owpg
---

docs/bed-probing-proposal.md, slice b. Config: z-tilt accepts endstop eddy-probe= (xy-position required, coil points inside the X/Y limits, span on coil X/Y, lift clearance above Z0, reading window lift +- max_probe_depth inside 0.5..calibrate height; the descent-floor check switch only). Machine: unhome Z before the re-home after eddy corrections; out-of-range wording ('level by hand'); pivots mentioned only for out-of-range after a correction. Sim: configs/sim/trident-eddy.kdl (includes the Trident, eddy on the EBB36 I2C header, Z on the eddy probe, probing lift 3). Completes ksk-1aom (the sim's eddy height already follows the bed model since ksk-lddy: prove it by test; fix docs/eddy-probe.md 'Simulator').

- [x] config rules and their tests
- [x] unhome-before-re-home, wording
- [x] configs/sim/trident-eddy.kdl
- [x] tests (proposal 'Tests', slice b table), including G28 + Z_TILT_ADJUST + print in kiseki-gcode
- [x] docs: config.md 'Z tilt', host-architecture 'Z tilt', eddy-probe 'Simulator', user guide
- [x] hwtest 290, 291 beans; ksk-1aom completed

## Summary of Changes

Simulator only; on the recommended option of every proposal decision (all still PROPOSED, nothing in docs/decisions.md). Hardware: hwtest 290 (ksk-oxkf), hwtest 291 (ksk-2q32).

- kiseki-config ztilt.rs: the eddy refusal replaced by the eddy rules: probe X/Y = point + eddy offset; coil points inside the X/Y limits; Z homing toward min at an xy-position required; clearance lift >= max(max-skew, max-total-correction) + 1 above Z 0; reading window via probing::check_eddy_window with D = the descent-floor worst case from the coil's homing point (ZTiltConfig::probe_depth, new); descent floor and check_switch switch only. Window hint rounded inwards, 'no lift fits' variant.
- kiseki-machine ztilt.rs: Inner::zt_depth (eddy D, window re-checked before motion); measure_bed with D; pivot hint after a correction only for switch failures and eddy out-of-window readings (every non-fault failure after a correction is still undone); eddy re-homing marks Z unhomed first; a failed re-homing says whether Z is homed and keeps Faulted.
- probe.rs: out-of-range readings say how far the bed at least lies from the homing point's (from the calibration's range), 'outside the eddy reading window: level it by hand first' (OUT_OF_WINDOW, out_of_window()).
- kiseki-gcode: progress line 'z-tilt: probe pass N (<kind> probe): ...'.
- configs/sim/trident-eddy.kdl (Trident + LDC1612 on the EBB36 I2C header, offset 0 20, lift 3, z-tilt 1/2/2, D 0.69).
- Tests: crates/kiseki-machine/tests/ztilt_eddy.rs (17), config z_tilt_with_the_eddy_probe, gcode mesh trident_eddy_home_z_tilt_mesh_and_a_heated_print; three on the slow list.
- Docs: proposal 'As built (slice b)', host-architecture 'Z tilt' / 'With the eddy probe', eddy-probe.md (new 'Z tilt with the eddy probe', 'Simulator' fixed), config.md, user guide 03/06/08/11 (chapters as renumbered by ksk-9el3), dev 08 and 12-status, development.md slow list, AGENTS.md index line. hwtests 290/291 bodies aligned with what was built.

## Fix round (review of bed-probe-b)

- Must fix 1: the re-homing after eddy corrections no longer unhomes Z (decision 3 changed to option (b), PROPOSED, recorded in the proposal): Z stays homed, its reference is shifted by ztilt::home_shift (the plane through the pivots' applied totals at the Z xy-position), then the ordinary homed eddy homing runs, so its approach floor (trigger - 1.5 mm, >= 0.3 mm) bounds every path. Any re-homing failure leaves Z unhomed (both probe kinds). Regression test no_path_after_a_correction_goes_below_the_homed_approach_floor (coil far / no metal / stale / bus / amplitude / frozen, abort, device fault on either device, at the final pass, before the re-homing and in its approach): lowest coil gap 0.501 mm (was -252.99). The 1.7 mm drop test became rehoming_finds_the_shifted_bed_and_faults_on_an_unpredicted_one.
- Should fix 2: hwtest 291 step (2) made deterministic (samples 1, dwell-ms 3000, unplug in the first point's reading after the correction), new step (3) coil fails before/during the re-homing with the floor as expected bound, e-stop in Setup; hwtest 290's expected re-homing updated.
- Notes: a fault during an undo is reported once (abort_during_the_undo_says_what_is_left); the 'up to about max-total-correction' statement replaced by the barycentric relation and the review's numbers; travel clearance -> draft bean ksk-yieg; real Trident 2/4/4 numbers in config.md and the user guide; out_of_window substring left (the constant is shared by producer and matcher; typing it changes the public MachineError).
