---
# blt-uuen
title: Driver register request retry policy (host)
status: todo
type: task
priority: low
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-27T00:13:08Z
parent: blt-ekw6
---

A driver transaction can fail transiently (BadCrc, NoReply after a glitch, Busy). kiseki_host::tmc2209 does not retry; decide a bounded retry for reads and for writes confirmed by IFCNT.
