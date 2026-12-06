---
# ksk-di85
title: 'Resonance slice 1b: ringing tower, shaper tower and ruler-formula macros'
status: todo
type: task
priority: normal
created_at: 2026-12-06T21:11:07Z
updated_at: 2026-12-06T21:11:08Z
parent: ksk-2xzs
blocked_by:
    - ksk-w4zz
---

Slice 1b of docs/resonance-measurement-proposal.md (route R1, sections 2.1, 2.2, 2.4). RINGING_TOWER, SHAPER_TOWER and RINGING_RESULT config macros in the Ender 3 and Trident configs: job-only, the wall parallel to X gives Y and the other way round, side at least V_MAX^2/A + 20 mm, notch at the acceleration zone, band speeds checked against printer.last_move.cruise (abort when capped), RINGING_RESULT takes BAND (never a typed speed). User doc in docs/user/12-macros.md; docs/config.md 'Input shaping' updated; sim runs of each macro.

- [ ] macros (Ender 3, Trident)
- [ ] user doc and config.md
- [ ] sim tests (fits bed and limits, capped band aborts, result line)
- [ ] hwtest beans (Ender 3, Trident)
