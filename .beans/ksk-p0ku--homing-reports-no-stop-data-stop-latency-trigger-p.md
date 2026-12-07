---
# ksk-p0ku
title: Homing reports no stop data (stop latency, trigger position) to the user
status: todo
type: task
created_at: 2026-12-07T06:16:17Z
updated_at: 2026-12-07T06:16:17Z
---

From ksk-k5sd (Trident 2026-12-06): the host prints no stop data for a homing (stop latency, trigger position, overshoot), which hwtests 133 and 138 expect to read. HomingReport/Approach carry overshoot and shift; kiseki-cli home and the console show none of it. Deferred from ksk-k5sd (its scope became the release-free driver switch).
