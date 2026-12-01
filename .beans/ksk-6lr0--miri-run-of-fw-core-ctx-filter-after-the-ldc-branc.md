---
# ksk-6lr0
title: Miri run of fw-core ctx_ filter after the ldc branch
status: todo
type: task
created_at: 2026-12-01T22:26:03Z
updated_at: 2026-12-01T22:26:03Z
---

Branch ldc added LinkCtx::eddy_probe_poll_time (pass-through, no unsafe); the fw-core Miri line was not run there (compile under Miri exceeded the per-call budget). Run it once.
