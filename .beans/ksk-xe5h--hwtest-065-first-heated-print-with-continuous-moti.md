---
# ksk-xe5h
title: "hwtest 065: First heated print with continuous motion"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-9ars
    - ksk-2tg5
    - ksk-f7w0
    - ksk-3mr2
---

Hardware test 65 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 65" or "#65" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** thermal control during queued runs and print-time
  thermal G-code on hardware.
- **Needs:** #55 (first heat-up), #59 if the model controller is used, #62
  and #63 (with filament, guard on), bed levelled, hand on the power
  switch, never unattended.
- **Do:** `(echo M17; cat configs/printers/test-print.gcode) | kiseki-printer
  --config configs/printers/ender3-skr-mini-test-fixture.kdl exec --file - --stats` (a
  one-shot; the `M17` in front because `exec` does not enable the motors;
  heated: bed 60 °C, hotend 205 °C, part fan
  off/half/full on layers 0/1/2, cool-down); watch the summary lines at
  the end. Repeat on the CoreXY with the EBB36 (hotend and extruder on CAN).
  No replacement yet (bean ksk-pylt): the standalone `gcode` also printed a heater hold
  line per heater (`heater hotend: held 205.0 °C within ...`); `--stats`
  prints the motion and device lines only, so the hold band has to be
  read from `kiseki-cli temps` against a daemon (`kiseki-cli batch FILE
  --stats` instead of the one-shot) or from the telemetry tap until it is
  added.
- **Expected:** extrusion refused before M109 has heated the hotend (try
  `kiseki-printer --config ... exec M17 'G1 E1'` on a cold machine first:
  "below `min-extrude-temp`", exit 1); no pause
  between moves, no fault, `least queued motion` at or above 100 ms on
  every device; the summary's `heater hotend: held 205.0 °C within ...`
  within ± 4 °C (bang-bang, hysteresis 2) and the bed within ± 3 °C
  (WAITING on bean ksk-pylt: that summary line is not printed until it
  is built; this expectation cannot be checked before); the
  part fan changes at the layer starts, not when the file is read (the host
  reads ahead); heaters off and the fan stopped after the last move. Pull
  the hotend thermistor plug mid-print once (second run, a few layers in):
  the machine faults (`SensorRange`), heater LED dark at once, motion
  stops, the fan keeps running. Run this thermistor-pull case against a
  running daemon (`kiseki-cli batch FILE`), not the one-shot: the
  one-shot's exit runs the daemon's shutdown, which turns heaters off and
  releases the motors and would mask what the fault itself did.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
