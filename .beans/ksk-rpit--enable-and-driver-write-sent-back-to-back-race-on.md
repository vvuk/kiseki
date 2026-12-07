---
# ksk-rpit
title: Enable and driver write sent back to back race on context-split devices
status: todo
type: bug
priority: low
created_at: 2026-12-07T06:49:44Z
updated_at: 2026-12-07T06:49:44Z
---

Review of ksk-k5sd (finding 5, older than that branch): L captures 'writing' when it forwards MotorEnable (link.rs), while driver_request reads ENABLED from M's published status. With Enable(true) queued to M but not yet published, a write is accepted as a non-retune write to any register (VACTUAL included), and M then enables because its 'writing' was captured false; the write later clears 'configured' on an enabled motor. The host stack always waits for the enable reply first; kiseki-device used by hand could pipeline the two. Fix direction: decide 'writing' in M, or have L treat a forwarded but unacknowledged enable as enabled.

- [ ] reproduce in a fw-core ctx test
- [ ] fix and regression test
