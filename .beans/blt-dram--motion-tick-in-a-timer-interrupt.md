---
# blt-dram
title: Motion tick in a timer interrupt
status: todo
type: task
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-ekw6
blocked_by:
    - blt-s6xx
---

Device::poll currently runs an unbounded catch-up loop, left on purpose for the real firmware. Restructure so segment evaluation runs from a fixed-rate timer ISR with bounded work, and poll handles only messages.

- [ ] Bounded ISR path, no catch-up loop
- [ ] Sim and e2e test still pass
- [ ] ISR time measured on the G0
