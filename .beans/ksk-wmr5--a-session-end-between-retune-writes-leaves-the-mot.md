---
# ksk-wmr5
title: A session end between retune writes leaves the motor enabled, configured and half retuned
status: todo
type: bug
priority: low
created_at: 2026-12-07T08:51:39Z
updated_at: 2026-12-07T08:51:39Z
---

From the ksk-k5sd delta review (note D2-1, 2026-12-07): if a host session ends during tmc2209::retune but outside a write, the motor stays enabled and configured with the retune partly applied (current still <= max(old, new)). The daemon's configure releases and re-sets every driver on the next connect; only a client that skips configure (kiseki-device by hand) could stream on it before the host-loss timeout. Options: the device marks a motor unconfigured at session end if a retune sequence is open, or the debug tool always runs configure first.
