---
# ksk-sbxc
title: "hwtest 010: Motion interrupt is alive; idle tick cost"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 10 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 10" or "#10" mean this bean).

Implementation: blt-dram

- [ ] **Closes:** blt-dram ("ISR time measured on the G0").
- **Equipment:** debug probe (defmt log).
- **Do:** leave the board idle for 30 s with the log attached.
- **Expected:** every 10 s
  `motion tick cost max N typical T device ticks (period 400)`. N is the
  longest SysTick body in 125 ns ticks, T the running mean. Measured on
  2026-11-28 before ksk-2823 (main e560642, SWD at a reduced tick rate):
  max 443, i.e. the idle tick took longer than its period and USB never
  came up (ksk-sta8). After ksk-2823 (idle early-outs, flash prefetch):
  unmeasured; #148 measures it. Anything near 400 means the tick overruns
  (and the guard trips, #149).
