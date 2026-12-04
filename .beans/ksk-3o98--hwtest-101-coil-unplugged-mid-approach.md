---
# ksk-3o98
title: "hwtest 101: Coil unplugged mid-approach"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 101 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 101" or "#101" mean this bean).

Implementation: ksk-i5di, ksk-qp36 (named in the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"; the test itself names no bean)

- [ ] **Closes:** the armed-probe error path (`EddyProbeError` / `EddyProbeStale`).
- **Do:** one daemon session (Z session rule). Start a Z homing from 8 mm with
  Z unhomed (or from up to 28 mm with Z homed: the known-Z floor
  bounds it) and pull the coil board's I2C cable (or its power) during
  the approach. Hand on the power switch and under the carriage: the
  fault keeps Z energised (`faulted-release-timeout "off"`) until
  `recover`, `disable` or the daemon stops.
- **Expected:** Z stops within milliseconds (bus error or stale), the
  device latches a `EddyProbeError`/`EddyProbeStale` `StopMotion` fault, homing
  fails, the machine faults; nothing continues towards the bed.
- **Also (broken coil, delta review):** the coil itself open (cut or
  lifted trace, or a jumper removed in series with it) and then shorted
  (a jumper across it), the I2C bus intact. First stationary: `kiseki-cli
  eddy status` shows errors (WD, ZC, UR or ALE), **never AHE / FAR alone**;
  then an armed approach from 8 mm unhomed (hand on the power switch): refused
  at arm or stopped at once with a fatal flag. This settles the VERIFY in
  `docs/eddy-probe.md` ("open or shorted coil"); if an open coil reads
  AHE only, it would pass as "far": record it and open a bean.
- **Also (homed approach floor, delta review):** Z homed, then raise
  `drive-current` until `kiseki-cli eddy status` reads FAR at 2 mm above the bed (or lift
  the coil on its mount), hand on the power switch, `home z`: the nozzle
  stops about 0.5 mm above the bed (trigger 2 - 1.5 mm) without touching
  it, the machine faults with the "approach floor" message. Restore
  `drive-current`.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
