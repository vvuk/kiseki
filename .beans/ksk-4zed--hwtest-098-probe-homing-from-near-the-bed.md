---
# ksk-4zed
title: "hwtest 098: Probe homing from near the bed"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 98 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 98" or "#98" mean this bean).

Implementation: ksk-g84e

- [ ] **Closes:** the lift-first path of probe Z homing (ksk-g84e, host round).
- **Do:** only after 191 (direction verified: the lift below is blind).
  One daemon session (Z session rule). After a calibration, move Z (homed) to
  about 1 mm above the bed and `home z`; then repeat from 2.5 mm (below
  trigger 2 + safe start 1). If the lift goes down, `invert-direction`
  is wrong: hand under the carriage, stop.
- **Expected:** homing first lifts 4 mm (`max(2 x retract, 2 + 1 + 1)`),
  then approaches and homes normally; the nozzle never moves down before
  the lift.
- **Also (re-arm lift, fix round):** if a homing ever reports the probe
  already past the trigger at arm, it lifts once (`2 x retract` clamped to
  the axis top when Z was homed, else 3 mm = trigger 2 + 1), reads again
  and either retries once or refuses; it never lifts a second time.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
