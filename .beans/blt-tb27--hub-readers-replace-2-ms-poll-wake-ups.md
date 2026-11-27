---
# blt-tb27
title: 'Hub readers: replace 2 ms poll wake-ups'
status: todo
type: task
priority: low
created_at: 2026-11-27T01:29:45Z
updated_at: 2026-11-27T01:29:45Z
---

From the blt-c2gb review. Each hub reader wakes every 2 ms (READER_WAIT) to run resend_due and check for shutdown: on a small host (Pi-class) that is ~500 wake-ups/s per link of power and scheduler noise. A blocking read plus a wake pipe/eventfd (shutdown, resend timer in one place) would remove them. Optimisation; measure first.
