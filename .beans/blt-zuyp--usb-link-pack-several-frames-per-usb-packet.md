---
# blt-zuyp
title: 'USB link: pack several frames per USB packet'
status: todo
type: task
priority: low
created_at: 2026-11-26T07:58:54Z
updated_at: 2026-11-26T07:58:54Z
parent: blt-ekw6
---

Optimisation idea, not needed now. The STM32 tx loop writes each frame as its own USB transfer (64-byte packets plus a short/ZLP end). Under heavy device->host traffic (sensor batches, credits) packing several queued frames into one packet would cut USB transactions. Also: table-driven CRC-16 if CRC time ever shows up in profiles.
