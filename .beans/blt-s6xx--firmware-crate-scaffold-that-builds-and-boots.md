---
# blt-s6xx
title: Firmware crate scaffold that builds and boots
status: todo
type: task
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-ekw6
blocked_by:
    - blt-6k02
---

New fw/ crate for the board on Embassy: memory layout, clocks, panic/defmt over the debug probe, blinky. Outside the host workspace default members so cargo test still works on the host.

- [ ] Builds for the target in release
- [ ] Flashes and boots via debug probe (user)
- [ ] Flash/RAM size reported
