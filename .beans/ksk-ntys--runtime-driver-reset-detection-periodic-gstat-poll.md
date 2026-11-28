---
# ksk-ntys
title: 'Runtime driver reset detection: periodic GSTAT poll while idle'
status: todo
type: feature
created_at: 2026-11-28T05:29:06Z
updated_at: 2026-11-28T05:29:06Z
---

A motor-supply (VM) cycle while MCU and host stay up resets TMC2209 registers (socket and board-bus paths alike); today it is noticed only at the next connect (bring-up checks GSTAT.reset). Poll GSTAT (reset, uv_cp) periodically while the device is quiet and fault/re-configure. docs/tmc2209.md 'Host loss and motor-supply cycles'.
