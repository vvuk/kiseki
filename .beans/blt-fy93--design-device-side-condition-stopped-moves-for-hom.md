---
# blt-fy93
title: 'Design: device-side condition-stopped moves for homing/probing'
status: in-progress
type: task
priority: low
created_at: 2026-11-26T07:42:49Z
updated_at: 2026-11-26T08:03:28Z
---

Prior art (docs/prior-art.md, Prunt 'loop moves'): device runs motion until a pin/sensor condition, stops locally, reports position at trigger. Bullet's protocol has no trigger-stop; decide wire shape (stream ended by an input edge, position-at-trigger report) before the protocol firms up.

Proposal written 2026-11-25: docs/triggered-stops.md (PROPOSED). Awaiting user answers to its four open questions before any implementation.

Decided 2026-11-26: reference = position at trigger tick; immediate stop only; keepalive mandatory across devices; user's printer has toolhead on CAN and mainboard on USB serial, so the host-relayed path is primary (dedicated print-time relay, RT threads, prebuilt stop messages, per-move measured stop latency). Open: latency targets, keepalive interval/timeout, final wire shape.
