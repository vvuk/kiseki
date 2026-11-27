---
# blt-624u
title: Shared KDL machinery (bullet-kdl) extracted from bullet-board
status: completed
type: task
priority: normal
created_at: 2026-11-27T02:01:08Z
updated_at: 2026-11-27T02:09:04Z
parent: blt-qxvy
---

Diagnostics, value/shape helpers, did-you-mean, include/replace/remove layering shared by board files and printer config.
- [x] crate bullet-kdl
- [x] bullet-board uses it, tests unchanged

## Summary of Changes
New crate bullet-kdl (Diagnostic/Error/Origin, Ctx, parse_document with depth check, shape/value helpers, edit-distance suggest/did_you_mean, Keyed + check_duplicates + apply_layer for whole-node replace and explicit remove). bullet-board now uses it (re-exports Diagnostic/Error/Origin; unknown nodes/properties/values get did-you-mean hints); board hash unchanged. Board gained motor_index/input_index/steppers/inputs helpers (firmware index order).
