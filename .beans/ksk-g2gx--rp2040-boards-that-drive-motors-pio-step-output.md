---
# ksk-g2gx
title: RP2040 boards that drive motors (PIO step output)
status: draft
type: feature
created_at: 2026-12-01T20:46:29Z
updated_at: 2026-12-01T20:46:29Z
---

Stage 2+ of the RP2040 port: steppers on an RP2040 board (docs/step-timing-proposal.md mentions PIO). kiseki-fw-rp currently runs fw-core with zero motors; motors need a StepOutput, a queue depth and the MotionCtx generic count from the board file, and a revisit of the single-core IrqCell argument if core 1 is used.
