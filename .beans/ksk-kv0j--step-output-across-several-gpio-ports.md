---
# ksk-kv0j
title: Step output across several GPIO ports
status: completed
type: task
priority: normal
created_at: 2026-11-27T23:59:13Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

fw build.rs refuses boards whose STEP pins span several GPIO ports. The Octopus V1.1's STEP pins are on ports C, E, F, G (PF13, PG0, PF11, PG4, PF9, PC13, PE2, PE6). Measure the multi-port slot loop and add a lower step-rate limit for it (docs/motion.md, Step output), or a per-port tick design.


## Progress 2026-11-28 (builder)
- [x] multi-port slots in fw-support step::emit (StepIo), per-port masks from board::STEP_PORTS, H7 settle read-back
- [x] per-build limit step::max_steps_per_tick: G0 1 port 25 (multi-port refused), H723 20/19/17/16 for 1..4 ports (upper-end estimates, fix round; were 22/20/19/17)
- [x] Octopus H723: 8 socket motors, KISEKI_UNUSED_MOTORS, PA14 warning
- [x] host tests, 8-motor sim test (kiseki-machine/tests/octopus.rs), docs, hardware tests 116-121
- [x] review (REVIEW-steps.md)
- [x] fix round: unused motors keep their index (inert slot, `Capabilities::unavailable_motors`, `Unavailable` errors, host bring-up refusal); H7 settle DSB; H7 limits lowered; G0 loop hoisted (73 cycles, ksk-xo4q closed); stale numbers; socket-motor bring-up warning
- [ ] delta review of the fix round
- [ ] hardware tests 116-121 (limits are estimates until 118)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 116 (ksk-j5rc, todo)
- hwtest 117 (ksk-gkhm, todo)
- hwtest 118 (ksk-eht6, todo)
- hwtest 119 (ksk-dxkz, todo)
- hwtest 120 (ksk-ywgi, todo)
- hwtest 121 (ksk-amrx, todo)
