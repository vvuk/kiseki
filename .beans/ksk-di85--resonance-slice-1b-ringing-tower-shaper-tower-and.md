---
# ksk-di85
title: 'Resonance slice 1b: ringing tower, shaper tower and ruler-formula macros'
status: in-progress
type: task
priority: normal
created_at: 2026-12-06T21:11:07Z
updated_at: 2026-12-06T23:15:30Z
parent: ksk-2xzs
blocked_by:
    - ksk-w4zz
---

Slice 1b of docs/resonance-measurement-proposal.md (route R1, sections 2.1, 2.2, 2.4). RINGING_TOWER, SHAPER_TOWER and RINGING_RESULT config macros in the Ender 3 and Trident configs: job-only, the wall parallel to X gives Y and the other way round, side at least V_MAX^2/A + 20 mm, notch at the acceleration zone, band speeds checked against printer.last_move.cruise (abort when capped), RINGING_RESULT takes BAND (never a typed speed). User doc in docs/user/12-macros.md; docs/config.md 'Input shaping' updated; sim runs of each macro.

- [ ] macros (Ender 3, Trident)
- [ ] user doc and config.md
- [ ] sim tests (fits bed and limits, capped band aborts, result line)
- [ ] hwtest beans (Ender 3, Trident)

## Note from the ksk-w4zz review (for the band check)

`printer.last_move.cruise` includes the `M220` speed factor: after `G1 X50 Y50 F3000`, `M220 S50`, `G1 X80 F3000` it reads 25 (50 without the factor); a zero-length `G1` queues nothing and leaves the previous value (50). A check of the form `cruise < V_i` ("the planner cut this band's speed") would therefore fire whenever `M220` is below 100 %, and console `M220` is allowed during a job. Decide between comparing with `V_i` times the factor and refusing to run under a factor. Do not change what the value is.
