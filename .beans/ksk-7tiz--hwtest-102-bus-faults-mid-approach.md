---
# ksk-7tiz
title: "hwtest 102: Bus faults mid-approach"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 102 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 102" or "#102" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** timeouts, bus recovery and the stop on faults.
- **Do:** one daemon session (Z session rule). During a Z approach at 5 mm/s
  (the Z `max-velocity`) from 8 mm unhomed or from up to 28 mm with Z
  homed (hand on the power switch and under the carriage), pull in turn
  SDA, SCL, the coil board's power, and short SDA to GND; then restore
  it. The approach moves in 1 mm steps with a 20 ms pause: pull during
  a step (watch it move).
- **Expected:** each time Z stops within 15 ms (`EddyProbeError` on `Bus`,
  or `EddyProbeStale` within `stale_ticks`; at 100 kHz a transfer times out
  after 4 ms); USB stays up, the IWDG does not
  reset, the log shows `SdaStuck`/`SclStuck` at most every 100 failures;
  after restoring the line the next `kiseki/eddy-probe/cfg` (or the
  automatic restore) works without a reboot.
- **Also (fix round):** every bus await is under `with_timeout(1 ms)` (4 ms at 100 kHz):
  with SDA shorted to GND the task must not hang (the log keeps showing
  failures every 10 ms), and an armed approach stops on `Bus` or stale.
- **Also (ksk-yr89, bus clear on slow pull-ups):** on the 100 kHz
  internal-pull-up image, after restoring the line the first recovery
  must report the bus free (no `SclStuck`/`SdaStuck` line once the line
  is back): the clear now waits up to 50 µs for each SCL rise before
  counting its high half (`i2c::RISE_WAIT_US`). A `SclStuck` with every
  line connected means the rise is slower than 50 µs: report it.
- **Also (ldc fix round, lines held through the pause):** after a
  failure the task drops the driver and holds SCL/SDA as released GPIOs
  with the internal pull-ups for the whole 10 ms pause (before, the
  STM32 pins went to analog mode and floated on this wiring). With the
  analyser (optional) on the first-run image: during the pauses between
  failures both lines sit high, no stray edges.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
