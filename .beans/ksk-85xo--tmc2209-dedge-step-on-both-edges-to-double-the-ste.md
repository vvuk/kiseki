---
# ksk-85xo
title: 'TMC2209 dedge: step on both edges to double the step rate'
status: todo
type: task
created_at: 2026-11-27T20:49:17Z
updated_at: 2026-11-27T20:49:17Z
---

Deferred from ksk-puy1. CHOPCONF.dedge=1 halves STEP edges per step. Must go through the driver configuration path and its configured gate (device must know dedge per motor before streaming), host/device step accounting exact, and the STEP level then carries position: forcing STEP to its safe level (panic, reset, all_off) can be a step, so position after such events is unknown (rehome). Worth it once the slot cost is measured (hardware test #69).
