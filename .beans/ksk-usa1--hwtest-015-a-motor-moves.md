---
# ksk-usa1
title: "hwtest 015: A motor moves"
status: scrapped
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 15 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 15" or "#15" mean this bean).

Implementation: blt-2twi

- [ ] **Closes:** blt-2twi ("Stream a move on the Ender 3; position check passes").
- **Equipment:** X motor connected, 12/24 V supply, hand near the power
  switch; carriage away from the end stops (the demo moves ~3 750 microsteps
  forward, a few mm at the default microstepping).
- **Do:** `$CLI --serial $DEV driver setup 0 --current 0.6`, then
  `$CLI --serial $DEV stream`, then `$CLI --serial $DEV motor disable 0`.
- **Expected:** superseded by test 31, which configures the driver first. Run
  31 instead. If this one is run without `driver setup` the driver works on
  power-up defaults with `GCONF.I_scale_analog = 1` and VREF unconnected, so
  the current is undefined (possibly near zero): a silent motor with correct
  STEP pulses in test 13 points at that, not at step generation. After the
  stream the motor **holds torque** (it stays enabled).

## Reasons for Scrapping

Superseded by hwtest 031, which configures the driver first.
