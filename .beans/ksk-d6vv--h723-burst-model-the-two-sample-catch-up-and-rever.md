---
# ksk-d6vv
title: 'H723 burst: model the two-sample (catch-up and reversal) tick in the H7 limit'
status: todo
type: task
created_at: 2026-12-01T17:44:16Z
updated_at: 2026-12-01T17:44:16Z
---

The H723 burst build (20 kHz, 400 device ticks) runs the same fw-core due rule and two-bank StepBuffer as the G0 after ksk-dphk, so a two-sample reversal tick is at most two bursts. Its limit (H7_SLOT_COST, 16 at four STEP ports) budgets one burst of 35 us in the 50 us tick and has no catch-up or reversal term: two bursts plus two evaluations of up to eight motors is roughly 80-90 us by the estimate, over one period and under two. Model it (as BurstCost does for the G0) and decide the limit when the H723 has run on hardware (hardware test #118 measures the loop). Not measured; the H723 has not run on hardware.
