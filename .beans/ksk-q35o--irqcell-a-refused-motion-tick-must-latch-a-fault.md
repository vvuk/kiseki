---
# ksk-q35o
title: 'IrqCell: a refused motion tick must latch a fault'
status: todo
type: bug
priority: high
created_at: 2026-11-30T01:51:42Z
updated_at: 2026-11-30T01:51:42Z
---

Review ctx3c minor 3 (2026-11-29): if IrqCell refuses a tick the outputs are set safe but no fault is recorded; the next tick turns the drivers back on and the move continues with steps silently lost. Cannot happen in a healthy system (all four callers checked) but only fires on a bug, so latch a fault there. Also from the same review: minor 1 (H pops a command without first publishing its state words; matters on a second core), minor 5 (SysTick 3,389 instructions: the per-command status update runs on every forwarded command, not a rare path). ksk-pwpe (interleaving tests on the real contexts) blocks step 4 and any dual-core port. Do before contexts step 4.
