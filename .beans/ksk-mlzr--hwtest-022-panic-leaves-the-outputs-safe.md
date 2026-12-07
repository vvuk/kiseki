---
# ksk-mlzr
title: "hwtest 022: Panic leaves the outputs safe"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 22 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 22" or "#22" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** PROPOSED decision "panic handler forces safe levels".
- **Equipment:** debug probe; logic analyser on X ENABLE PB14 and X STEP
  PB13; no motor.
- **Do:** `(cd fw && cargo run --release --features panic-test)`, then
  `$DEVICE --serial $DEV stream`. The image panics 0.1 s after a driver becomes
  enabled. Afterwards reflash a normal image.
- **Expected:** log `panic: panic-test: deliberate panic with a motor busy`,
  probe-rs reports a HardFault. PB14 goes high (driver disabled) within
  microseconds of the last STEP pulse and stays high; STEP stays low; the
  status LED is steady on; heater/fan pins stay low. The IWDG is frozen
  while the probe halts the core (DBGMCU), so under probe-rs the board may
  sit there; **repeat without the probe attached** (flash the panic-test
  image, detach, then `stream`): about 0.5 s after the panic the board
  resets (USB re-enumerates, LED 2 flashes), and `$DEVICE --serial $DEV identify`
  prints `independent_watchdog: true` plus the WARNING line. Record on the
  analyser what PB14 and the heater/fan pins do in the reset-to-init
  window (should match test 20).
  A probe attached after the reset finds no panic message (the reset clears
  the log ring); it is there afterwards only with the watchdog off.
