---
# ksk-1ddb
title: Follow-ups from the transmit-room review (movecost round 5 minors)
status: todo
type: task
priority: normal
created_at: 2026-11-29T21:51:48Z
updated_at: 2026-11-29T21:51:48Z
---

From review-movecost-r5 (2026-11-29), all minor: (1) CAN: a forget frame queued behind a message waiting for room is handled only after a slot frees; docs/decisions.md claim 'session end handled at once' overstated. (2) driver, socket and probe tasks should skip finish_* when the wait ends with SessionEnded. (3) a stopped USB write can leave one old packet in the endpoint, read by the host on reopen (same on older main): document, hardware test #166. (4) print queue's lost-reply error always says 'firmware bug'; a reply lost on the link gets the same message.
