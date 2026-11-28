---
# ksk-t6y4
title: Drop unused FDCAN FdFrame paths in classic-mode CAN
status: todo
type: task
priority: low
created_at: 2026-11-28T08:14:50Z
updated_at: 2026-11-28T08:14:50Z
parent: ksk-3nj3
---

Registers::read::<FdFrame> (372B) linked alongside read::<Frame> though EBB36 runs FDCAN in classic mode. Check whether embassy-stm32 usage pulls both; avoid FD API if possible.
