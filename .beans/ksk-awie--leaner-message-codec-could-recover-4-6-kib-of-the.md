---
# ksk-awie
title: Leaner message codec could recover 4-6 KiB of the EBB36 image
status: todo
type: task
priority: normal
created_at: 2026-12-06T01:24:47Z
updated_at: 2026-12-06T01:25:02Z
---

Idea (low priority). Message encode/decode is about 12 KiB of the EBB36 image (serde + postcard inlined per message type). A leaner codec might recover 4 to 6 KiB but touches every message (wire/evaluator change: SCHEMA_HASH changes). Parked by ksk-npum.
