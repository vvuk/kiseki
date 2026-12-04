---
# ksk-0pno
title: "hwtest 099: Trigger overshoot at speed"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 99 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 99" or "#99" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the latency budget (about 8 ms from crossing to stop at
  250 samples/s on a 400 kHz bus, about 10.1 ms at 100 kHz with a 10 µs
  bit, about 11.5 to 12 ms at the slow-rise SCL period (195),
  `docs/eddy-probe.md`).
- **Do:** one daemon session (Z session rule), Z homed, start at 8 mm. Home Z
  at 2, 3, 4 and 5 mm/s (`homing { speed }`; Z `max-velocity` is 5 in
  the first-run config); record the reported overshoot and stop latency.
  The approach runs 1 mm steps (2/3 mm near the trigger) at `max-accel
  100`: a step reaches its cruise speed after v^2/(2a) (0.125 mm at
  5 mm/s), so the trigger normally fires at the commanded speed; if it
  fires in a step's last 0.125 mm the speed is lower: report the speed
  at the trigger instant (from the step's position at the stop, or the
  analyser on STEP) and compare with that.
- **Expected:** overshoot at most about speed-at-trigger x the latency
  for the SCL period measured in 195: 10.1 ms at a 10 µs bit (30 µm at 3
  mm/s, 51 µm at 5 mm/s), up to about 12 ms at the slow end (36 µm at 3
  mm/s, 60 µm at 5 mm/s); the nozzle never touches
  the bed during the approach.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
