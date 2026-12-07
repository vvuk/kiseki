---
# ksk-j6xs
title: 'Eddy Z approach: a final step of a few microsteps reports ''stuck'' instead of the floor fault'
status: todo
type: bug
priority: low
created_at: 2026-12-07T08:51:39Z
updated_at: 2026-12-07T08:51:39Z
---

From the ksk-k5sd delta review (2026-12-07): ksk-k5sd's fix in kiseki-machine eddy_probe.rs counts less than one Z microstep of approach left as exhausted (floor fault). A leftover of a few microsteps can still end as the 'stuck' fault instead of the floor fault. Both are faults; only the message is wrong. Decide a threshold (e.g. below the approach's stuck-detection distance) and test it.
