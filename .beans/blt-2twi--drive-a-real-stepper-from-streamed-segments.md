---
# blt-2twi
title: Drive a real stepper from streamed segments
status: todo
type: task
created_at: 2026-11-26T02:39:01Z
updated_at: 2026-11-26T02:39:01Z
parent: blt-ekw6
blocked_by:
    - blt-8ygf
    - blt-dram
---

Fixed-rate forward-differencing step generator on the board's stepper drivers (TMC2209 UART config as needed). bullet-cli stream moves an axis, and the position check stays bit-exact against the host mirror.

- [ ] StepOutput impl (step/dir/enable)
- [ ] Driver configuration minimal path
- [ ] Stream a move on the Ender 3; position check passes
- [ ] Step timing captured on logic analyser
