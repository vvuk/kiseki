---
# ksk-uogc
title: "hwtest 215: Relayed-trigger latency, Eddy USB to the SKR (drivers off first)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 215 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 215" or "#215" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] Bench, Z driver held off (or a bench image): arm a probe stop group
  with the SKR's Z motor as member and trigger it by bringing metal to the
  coil; record the Eddy's sample tick, the SKR's stop tick (both mapped to
  host time) and the host arrival times of `Triggered` and of the relayed
  stop. Repeat 50 times and record the distribution. No pass bound: the
  estimate in `docs/rp2040.md` (relay part about 1.5 ms typical, 3.7 ms
  worst) and the simulator's 4.2 ms model different things and agree only
  roughly; investigate anything above 10 ms (the keepalive's 50 ms is the
  hard bound).
