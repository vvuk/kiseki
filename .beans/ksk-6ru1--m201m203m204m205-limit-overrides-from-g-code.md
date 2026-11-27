---
# ksk-6ru1
title: 'M201/M203/M204/M205: limit overrides from G-code'
status: todo
type: task
priority: low
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-27T18:19:40Z
parent: ksk-ppoi
---

Slicers emit accel/velocity limits; today they are unknown commands. Apply to later moves only (never lower limits of queued moves: the committed-prefix invariant needs non-decreasing limits).
