---
# ksk-anuh
title: 'Design: precisely timed step output in firmware'
status: completed
type: task
priority: high
created_at: 2026-11-29T08:07:29Z
updated_at: 2026-11-29T08:27:22Z
---

Write docs/step-timing-proposal.md: sub-tick step timing (computation, emission mechanisms per chip, tick rate, recommendation, migration, open questions). Design only, no code.
- [x] proposal written
- [x] AGENTS.md index row, decisions OPEN row
- [x] committed

## Summary of Changes

Wrote docs/step-timing-proposal.md (design only): chord placement with error bound, G0 TIM2-compare event interrupt (G0 DMA cannot reach IOPORT GPIO, RM0444 Rev 6 pp. 58-59), H723 TIM23-paced DMA playback with dead-man gate, RP2040 PIO outline, tick rate, migration plan, open questions. Index row in AGENTS.md, OPEN row in decisions.md, reference PDF list updated. Awaiting user review; implementation beans follow the review.
