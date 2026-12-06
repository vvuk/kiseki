---
# ksk-iq0w
title: 'hwtest 284: Octopus H723: socket reads during motion and homing, motion tick undisturbed'
status: todo
type: task
priority: normal
created_at: 2026-12-06T22:35:08Z
updated_at: 2026-12-06T22:35:18Z
parent: ksk-8oub
blocked_by:
    - ksk-i1va
---

Hardware test 284 (references like "test 284" or "#284" mean this bean).

Implementation: ksk-exc3

- [ ] **Closes:** reads during motion and homing on socket lines without disturbing the motion tick (docs/tmc2209.md "Socket lines": one masked section of two register writes per transaction; the DMA's bus accesses). Replaces 124 (b, c), 129 and 131 (scrapped).
- **Equipment:** Octopus V1.1 H723 with modules in sockets 0 and 1, motors attached, logic analyser; a `bench-stream` build for the tick statistics if available.
- **Do:** analyser on PC4 and MOTOR1's STEP pin. (a) Long move on MOTOR1 at a high step rate; during it `$DEVICE driver read 0 DRV_STATUS` in a loop (100/s) and `driver read 1 DRV_STATUS` (the moving motor's own module). (b) The same loop during a homing move (stop group armed, endstop or DIAG trigger) and during a probing-style triggered move. (c) Compare the motion tick's entry lateness (`late_max`, 10 s tick-stats log or `bench stream` pages) and lost ticks with and without the read loop; STEP edge timing on the analyser with and without.
- **Expected:** (a) every read succeeds (no `MotorActive`, no `Busy`), values plausible (DRV_STATUS of the moving motor changes with load); (b) reads succeed with the group armed; the homing stop and its reported position are unaffected (within the homing repeatability of 138); (c) `late_max` with the loop no more than a few us above without it (no 87 us steps, no merged ticks, no `Late` fault, no overrun guard trip); STEP intervals unchanged within the burst quantisation. Host: USB requests answered during the loop (transmit phase 460 us per read).
