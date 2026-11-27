---
# ksk-0ryp
title: 'M2: host control, machine, config, G-code'
status: completed
type: task
priority: normal
created_at: 2026-11-27T08:18:30Z
updated_at: 2026-11-27T08:43:22Z
parent: ksk-11g0
---

Milestone of the thermal epic.

## Summary of Changes
- kiseki-config: heater/fan nodes (sensor types incl. 3-point Steinhart-Hart, limits, control bang-bang/model, runaway numbers, heater-linked fans), resolution and beta-model warnings; board thermistor series-ohm; Board::thermal_index.
- kiseki-machine thermal: device configuration in raw units, control per report with duty+deadline (2 s), host monitor (not heating, temperature lost, stuck on, model divergence) -> machine fault, heaters off on every machine fault/shutdown/drop, waits, calibration (fit), fan links; homing keeps thermal control (trigger::run_with_idle); sim printer thermal plants.
- G-code M104/M109/M140/M190/M105/M106/M107; CLI temps/heat/wait/fan/calibrate; printers/heat.gcode; tests in virtual time.
