---
# ksk-di85
title: 'Resonance slice 1b: ringing tower, shaper tower and ruler-formula macros'
status: completed
type: task
priority: normal
created_at: 2026-12-06T21:11:07Z
updated_at: 2026-12-06T23:48:44Z
parent: ksk-2xzs
blocked_by:
    - ksk-w4zz
---

Slice 1b of docs/resonance-measurement-proposal.md (route R1, sections 2.1, 2.2, 2.4). RINGING_TOWER, SHAPER_TOWER and RINGING_RESULT config macros in the Ender 3 and Trident configs: job-only, the wall parallel to X gives Y and the other way round, side at least V_MAX^2/A + 20 mm, notch at the acceleration zone, band speeds checked against printer.last_move.cruise (abort when capped), RINGING_RESULT takes BAND (never a typed speed). User doc in docs/user/12-macros.md; docs/config.md 'Input shaping' updated; sim runs of each macro.

- [x] macros (Ender 3, Trident)
- [x] user doc and config.md
- [x] sim tests (fits bed and limits, capped band aborts, result line)
- [x] hwtest beans (Ender 3, Trident)

## Note from the ksk-w4zz review (for the band check)

`printer.last_move.cruise` includes the `M220` speed factor: after `G1 X50 Y50 F3000`, `M220 S50`, `G1 X80 F3000` it reads 25 (50 without the factor); a zero-length `G1` queues nothing and leaves the previous value (50). A check of the form `cruise < V_i` ("the planner cut this band's speed") would therefore fire whenever `M220` is below 100 %, and console `M220` is allowed during a job. Decide between comparing with `V_i` times the factor and refusing to run under a factor. Do not change what the value is.


Hardware tests: hwtest 287 (ksk-uuxq, Ender 3), hwtest 288 (ksk-1fo2, Trident). Nothing here has been printed.
Deferred: ksk-nq5g (one shared include file instead of two identical blocks).

## Summary of Changes

- RINGING_TOWER, RINGING_RESULT, SHAPER_TOWER and hidden helpers RESONANCE_TOWER_BASE/_LAYER/_END as one block of identical text at the end of configs/printers/ender3-skr-mini-eddy.kdl and trident-manta-ebb36.kdl (an include was tried; ~110 tests copy the Trident config to temp dirs where it would not resolve). No Rust changed.
- Tower: single wall, CCW from the front-left corner, shaping off, M220 S100, bands at round(V_MIN + (V_MAX-V_MIN)(i-1)/(BANDS-1), 2) mm/s (defaults 30/50/5), notch = 1 mm gap at V^2/2A on the first 2 layers of each band, side refused below V_MAX^2/A + 20, bed (0 to the axis maximum) and Z fit checked with margin, job-only, homed required, heats itself, brim, prime line, end sequence. After every wall |printer.last_move.cruise - V| <= 0.5 % or ABORT (M220 choice: reset to 100 at start, any factor during the tower aborts). Warning below 2000 mm/s^2 (Ender 3 as committed: 500).
- RINGING_RESULT: f = V_band N / D from the band number (same formula text; V_MIN, V_MAX, BANDS required, no defaults; the tower prints the exact line to use), the input-shaper child line and a SET_INPUT_SHAPER line; refusals for bad band, N, D, frequency outside 5-500 Hz, axis, type.
- SHAPER_TOWER: FREQ_X/FREQ_Y times FROM 0.7 .. TO 1.3 over 7 bands, one TYPE, table first.
- Tests: crates/kiseki-gcode/tests/resonance_towers.rs (15, both printers, planned moves via the capture hook).
- Docs: user/12-macros.md 'Ringing tower', config.md 'Input shaping', user/05, proposal 2.6, dev/12-status; handoff docs/handoff/ksk-di85.md.
- Fix round 1 (review ksk-di85-review): RINGING_RESULT layout parameters required and echoed by the tower; fit check on the bed (0 to axis max) and end park on the bed; where to measure (Y on the back wall) and ripple-count wording; whole-tower tests with the constant-speed window on the slow list; notch, 180 C and web-start doc lines.
