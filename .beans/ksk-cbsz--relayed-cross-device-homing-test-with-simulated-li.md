---
# ksk-cbsz
title: Relayed cross-device homing test with simulated link jitter
status: todo
type: task
priority: low
created_at: 2026-11-28T07:46:52Z
updated_at: 2026-11-28T07:46:52Z
---

Simulated links default to zero jitter, so the clock uncertainty of the relayed X stop (trident example) is exactly 0. Add a test with jitter on the CAN link asserting the uncertainty is non-zero and bounded, and that the homing result accounts for it. Low priority; found in the ksk-7dhw review.
