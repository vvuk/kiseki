---
# ksk-l3nj
title: Hardware PWM for fans
status: todo
type: task
created_at: 2026-11-27T08:47:04Z
updated_at: 2026-11-27T08:47:04Z
parent: ksk-11g0
---

Fans use fw-core software PWM at 100 Hz from the motion tick. Timer PWM (higher frequency, quieter, less interrupt work) on boards where the fan pin has a timer channel.
