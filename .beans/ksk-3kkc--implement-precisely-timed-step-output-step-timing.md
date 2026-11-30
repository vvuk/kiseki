---
# ksk-3kkc
title: Implement precisely timed step output (step-timing proposal, accepted 2026-11-29)
status: todo
type: feature
priority: high
created_at: 2026-11-30T02:41:04Z
updated_at: 2026-11-30T02:41:04Z
---

Implements docs/step-timing-proposal.md (accepted with all section 8 recommendations; G0 tick 10 kHz). Migration plan section 7. Rounds: (A) steps 2+3: fw-support placement (chord, reciprocal), per-tick event table, merging and budget, DIR clamps, late fill, host property tests; fw-core evaluates one tick ahead, StepOutput carries fraction and d1, simulator records sub-tick step times, e2e checks. (B) step 4: G0 TIM2-compare event interrupt behind a build option, priorities 0 events / 1 M / 2 H+HAL, bench profiles, mirror STEP bits on EXP1 header pins (PB5/PB8/PB9) for the logic analyser. (C) driven motors comparison, timed output default, 10 kHz. (D) H723 DMA playback with dead-man, EBB36. Related: ksk-afus (step-limit profile fails; the event budget replaces the 25 steps/tick limit), ksk-dhie.
