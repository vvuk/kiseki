---
# ksk-xo4q
title: 'G0 step loop: recover the 4 cycles per slot lost in step::emit'
status: completed
type: task
created_at: 2026-11-28T04:33:12Z
updated_at: 2026-11-28T04:33:12Z
---

Since ksk-kv0j the single-port slot loop (now generic, step::emit) reloads the BSRR address from the literal pool on each edge: about 82 cycles per slot instead of 78 on the G0B1 (docs/motion.md, Step output). Optimisation only; consider after hardware test #73 measures the tick cost.

## Summary of Changes

Done in the ksk-kv0j fix round: the single-port loop is out of line (`step::pulse_run_one`, `#[inline(never)]`, count-down loop) and `Io::write_port` indexes the const `STEP_GPIO` table, so the words, the BSRR address and the TIM2 address stay in registers. Release disassembly (SKR, G0B1): besides the two waits 16 cycles per slot before ksk-kv0j (~78 total), 20 on the first ksk-kv0j version (~82), 11 now (~73 total, 1.1 us). docs/motion.md and step.rs comments updated.
