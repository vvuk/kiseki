---
# ksk-sr7b
title: Bounded memory for very long runs
status: todo
type: task
priority: low
created_at: 2026-11-27T18:19:40Z
updated_at: 2026-11-27T18:19:40Z
parent: ksk-ppoi
---

Run state is bounded (stream logs are trimmed to unacked segments) except MotionStats::sync (capped at 100k checkpoints). Check nothing else grows with print length (hours).
