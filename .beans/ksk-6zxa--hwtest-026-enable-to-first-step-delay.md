---
# ksk-6zxa
title: "hwtest 026: Enable-to-first-step delay"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 26 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 26" or "#26" mean this bean).

Implementation: blt-p0ew

- [ ] **Closes:** blt-p0ew (enable timing note).
- **Equipment:** logic analyser on X ENABLE PB14 and X STEP PB13.
- **Do:** after test 30 (driver configured, motor supply on, motor
  connected), capture ENABLE, STEP and, if available, a current probe on one
  X coil. Run `$DEVICE --serial $DEV motor disable 0`, then
  `$DEVICE --serial $DEV move 0 1600 2` (enables, sleeps `ENABLE_SETTLE` =
  130 ms, then starts 50 ms ahead). Then measure the minimum the driver
  needs: build a host-side experiment by hand with
  `motor enable 0` followed immediately by `call kiseki/motion/start` with a
  start tick 1, 5, 20 ms after the `EnableAck.since` tick, in StealthChop and
  in SpreadCycle (`driver setup 0 ... --spreadcycle`).
- **Observe:** ENABLE falling to first STEP rising; whether the first steps
  are lost (position check still passes on the host side: it only checks
  pulses; watch the motor or count with an encoder/marker); coil current
  ramp after ENABLE.
  End with `$DEVICE --serial $DEV motor disable 0`.
- **Expected:** the gap from `move` is >= 180 ms. The datasheet states no
  ENN-to-STEP time; the only related figure is StealthChop's standstill
  tuning AT#1 (<= 130 ms at standstill with run current, datasheet Rev. 1.08
  section 6.1, p. 38), which is what `ENABLE_SETTLE` uses. Record the
  shortest gap at which no step is lost, per chopper mode, in bean blt-p0ew;
  shorten `kiseki_host::tmc2209::ENABLE_SETTLE` if the data allow
  (decision "enable settle is host-side", docs/decisions.md).
