---
# ksk-90f8
title: Other UART driver kinds (TMC2208, TMC2226) as board drivers and socket modules
status: todo
type: feature
priority: normal
created_at: 2026-11-28T05:21:46Z
updated_at: 2026-12-03T07:08:03Z
---

Deferred from ksk-4jsr (socket lines). See docs/tmc2209.md 'Socket lines' and 'Not done'.


## Merged from blt-icei
### Other TMC UART drivers (TMC2208, TMC2226) on the driver register bus

The wire (DriverKind) and fw-core are chip-agnostic; add DriverKind variants, board-file driver kinds, codec differences (TMC2208 has no addressing: single driver per bus) and host register modules. Datasheets only (clean-room).
