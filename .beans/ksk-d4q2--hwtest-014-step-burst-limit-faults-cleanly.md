---
# ksk-d4q2
title: "hwtest 014: Step-burst limit faults cleanly"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 14 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 14" or "#14" mean this bean).

Implementation: blt-dram, ksk-puy1

- [ ] **Closes:** PROPOSED decision "at most 25 steps per motor per motion
  tick" (parallel step slots, docs/decisions.md), blt-dram, ksk-puy1.
- **Equipment:** logic analyser on E STEP PB3 (optional). No motor on E.
- **Do:** start a stream on motor 3 (E) whose first sample takes 26 steps
  (`d1 = 26 << 19` at duration 100, where the wire carries 19 fractional
  bits), then read the latched fault:

  ```sh
  T=$($DEVICE --serial $DEV call kiseki/clock | tr -dc 0-9)
  $DEVICE --serial $DEV call kiseki/motion/start \
    "{\"motor\":3,\"seq\":0,\"start\":$(( (T + 8000000) % 4294967296 )),\"end\":false,\"segment\":{\"duration\":100,\"d1\":13631488,\"d2\":0,\"d3\":0}}"
  sleep 2
  $DEVICE --serial $DEV clear-fault
  ```

  (If `call` rejects the JSON, check the field names in `schema-out/`.)
- **Expected:** the start call returns `Ok`; `clear-fault` prints
  `cleared Fault { source: Motor(3), code: Late, severity: StopMotion, ..., detail: 26 }`.
  On the analyser: exactly one burst of 26 pulses, then nothing. Since
  protocol 8 the start needs `$DEVICE --serial $DEV driver setup 3 --current 0.3`
  and `$DEVICE --serial $DEV motor enable 3` first (otherwise
  `Err(DriverUnconfigured)` / `Err(MotorDisabled)`), with 12/24 V on; E
  ENABLE (PD1) stays active after the `StopMotion` fault (faults keep
  holding torque). End with `$DEVICE --serial $DEV motor disable 3`.
- **Negative case:** repeat with `"d1":-13631488` (after `clear-fault`).
  Expected the same fault with `detail: 26` (magnitude, not `4294967270`),
  one burst of 26 pulses with E DIR (PB4) changed at least 250 ns before the
  first pulse.
