---
# ksk-khi4
title: Own classic-only CAN driver could save 4-5 KiB of the EBB36 image
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:24:47Z
updated_at: 2026-12-06T01:25:02Z
---

Idea (low priority). The CAN stack is about 16.5 KiB; embassy's FDCAN carries FD-frame paths that are never used. An own classic-only driver might save 4 to 5 KiB. Parked by ksk-npum.
