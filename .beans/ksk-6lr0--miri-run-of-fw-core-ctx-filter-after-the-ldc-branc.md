---
# ksk-6lr0
title: Miri run of fw-core ctx_ filter after the ldc branch
status: completed
type: task
priority: normal
created_at: 2026-12-01T22:26:03Z
updated_at: 2026-12-01T22:46:31Z
---

Branch ldc added LinkCtx::eddy_probe_poll_time (pass-through, no unsafe); the fw-core Miri line was not run there (compile under Miri exceeded the per-call budget). Run it once.

## Summary of Changes

The ldc reviewer ran the fw-core Miri line on db7aba28: `ctx_` 25 passed, `tests_schedule` 10 passed, 1 ignored. The fix round touched fw-core again (the `Probes::EDDY_PROBE` gate, a rename) and ran it once more on the rebased result (see the ldc fix report).
