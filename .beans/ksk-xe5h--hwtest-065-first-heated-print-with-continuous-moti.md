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

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** thermal control during queued runs and print-time
  thermal G-code on hardware.
- **Needs:** #55 (first heat-up), #59 if the model controller is used, #62
  and #63 (with filament, guard on), bed levelled, hand on the power
  switch, never unattended.
- **Do:** `kiseki-cli --config configs/printers/ender3-skr-mini.kdl gcode
  configs/printers/test-print.gcode` (heated: bed 60 °C, hotend 205 °C, part fan
  off/half/full on layers 0/1/2, cool-down); watch the summary lines at
  the end. Repeat on the CoreXY with the EBB36 (hotend and extruder on CAN).
- **Expected:** extrusion refused before M109 has heated the hotend (try
  `G1 E1` on a cold machine first: "below `min-extrude-temp`"); no pause
  between moves, no fault, `least queued motion` at or above 100 ms on
  every device; the summary's `heater hotend: held 205.0 °C within ...`
  within ± 4 °C (bang-bang, hysteresis 2) and the bed within ± 3 °C; the
  part fan changes at the layer starts, not when the file is read (the CLI
  reads ahead); heaters off and the fan stopped after the last move. Pull
  the hotend thermistor plug mid-print once (second run, a few layers in):
  the machine faults (`SensorRange`), heater LED dark at once, motion
  stops, the fan keeps running.
