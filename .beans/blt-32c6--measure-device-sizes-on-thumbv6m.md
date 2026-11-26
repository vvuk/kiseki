---
# blt-32c6
title: Measure device sizes on thumbv6m
status: todo
type: task
priority: low
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-ekw6
blocked_by:
    - blt-s6xx
---

The 1,672 B device state and 48 B queue slot were measured on the host; the 16.8 KB .text probe excludes Embassy, USB and drivers. Measure real flash/RAM on the Cortex-M0+ target.

- [ ] size_report equivalent for thumbv6m
- [ ] Full firmware image size breakdown
