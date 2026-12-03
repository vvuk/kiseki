---
# ksk-v30n
title: "hwtest 103: CPU cost at the step-rate limit"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 103 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 103" or "#103" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the sampling task's cost.
- **Do:** run a Z move near the step-rate limit with the probe sampling
  at 250 samples/s and streaming; read the longest motion tick (logged
  every 10 s) and compare with the same move with the probe off
  (no `eddy-probe` `--config-node`).
- **Expected:** no `Late` or tick-overrun fault; longest tick grows by at
  most a few µs (I2C and DMA interrupts only).
- **Also:** the probe task shares the executor with the supervisor;
  blocking parts (embassy BUSY waits up to the transfer timeout, 1 ms or
  4 ms at 100 kHz; bus recovery about 0.15-0.2 ms, at most about 0.7 ms)
  delay it: with SDA shorted, check no supervisor deadline or host-loss
  timer misfires.
- **Also (ldc review note 9):** on the STM32 every good transfer
  busy-waits in thread mode after its DMA (`wait_tc`, BUSY): computed
  about 0.2 ms per register read at 100 kHz (0.3 ms with slow edges),
  0.55 to 0.9 ms per poll with data. Measure it (a GPIO toggled around
  the task's poll, or the executor's idle time) and record it.
