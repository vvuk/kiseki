---
# ksk-silu
title: "hwtest 161: Panic log after the defmt switch (ksk-184d)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 161 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 161" or "#161" mean this bean).

Implementation: ksk-184d

- [ ] **Closes:** ksk-184d (panic message through defmt).
- **Equipment:** as #151 (SKR Mini, debug probe), 12/24 V, no motor.
- **Build:** `cargo build-fw btt-skr-mini-e3-v3.0 --board --features panic-test`.
- **Do:** as the existing panic test: enable a driver and let the
  deliberate panic fire.
- **Expected:** outputs safe and LED on exactly as before; the log shows
  `panic at kiseki-fw-stm32/src/motion.rs:<line>: panic-test: deliberate
  panic with a motor busy` (location and message).
