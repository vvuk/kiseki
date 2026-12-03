---
# ksk-uu52
title: "hwtest 140: Sensorless homing: false and missing stalls, DIAG pulse width"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 140 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 140" or "#140" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** the failure paths of sensorless homing on hardware and the
  unknown DIAG pulse width (the device samples DIAG every motion tick: 100 us on a G0 burst image at 10 kHz, 50 us on the H723).
- **Equipment:** the Trident; a scope or logic analyser on DIAG0.
- **Do:** (a) scope DIAG0 during `home x` and measure the stall pulse width
  and repetition; (b) set `threshold 1`, `home x`; (c) set `threshold 255`,
  `home x`; (d) start `home x` with the head 1 mm from the end; (e) pull
  the MOTOR0-DIAG jumper and `home x`.
- **Expected:** (a) pulses wider than the motion tick of the image under
  test (more than 100 us on the SKR, more than 50 us on the H723; a
  pulse of 50-100 us can be missed by a G0 burst image and does NOT pass
  there), or repeated while stalled (record both); (b) and (e) "no stall detected" after travel + 10 mm at
  most, belts skipping at the end meanwhile (keep it short: power switch);
  (c) "before the move reached its speed" twice, or a stop mid-travel
  (then it is a silent false home: note the position); (d) a back-off and a
  good home; after every failure the drivers are back in SpreadCycle.
