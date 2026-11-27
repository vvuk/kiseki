---
# blt-icei
title: Other TMC UART drivers (TMC2208, TMC2226) on the driver register bus
status: todo
type: feature
priority: low
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-27T00:13:08Z
parent: blt-ekw6
---

The wire (DriverKind) and fw-core are chip-agnostic; add DriverKind variants, board-file driver kinds, codec differences (TMC2208 has no addressing: single driver per bus) and host register modules. Datasheets only (clean-room).
