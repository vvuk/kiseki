---
# ksk-sm2s
title: 'Machine slice: passive temperature range wait and immediate heater cutoff'
status: todo
type: task
priority: normal
created_at: 2026-12-04T21:28:06Z
updated_at: 2026-12-04T22:28:23Z
parent: ksk-enc8
---

Slice 1: wait on a standalone sensor or a heater thermistor with a bounded, interruptible drain and wait; clear every heater immediately and invalidate older queued targets. Verify in virtual time. See docs/std-heater-macros-proposal.md.
