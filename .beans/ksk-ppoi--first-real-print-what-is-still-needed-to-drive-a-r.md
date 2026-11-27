---
# ksk-ppoi
title: 'First real print: what is still needed to drive a real printer'
status: todo
type: epic
created_at: 2026-11-27T08:09:57Z
updated_at: 2026-11-27T08:09:57Z
---

User goal (2026-11-27): be able to drive a real printer soon. Known gaps, in rough order:
1. Land in-flight branches on main: vt-harden, firmware (watchdog/reboot/LED), identity (device id, CAN discovery, passive scan), config (raw pins, pulls, stepper mapping, optional second approach, faulted release, RT default).
2. Temperature sensing: ADC support in firmware + protocol, thermistor conversion (calibration curves / tables / coefficients for common sensor types, pull-up value from the board file), sensor fault detection (open/short).
3. Heaters: PWM/bang-bang outputs, control loop (user: 'we can probably get away with bang-bang for now, but we should do much better' -> start simple, design for a model-based controller), device-side thermal safety (max temp, sensor fault, heating-rate/runaway check, heaters off on host loss, fault and watchdog reset).
4. Fans (PWM), part cooling, heater-linked fans.
5. Extruder axis: E motion, G1 E, G92, M82/M83, cold-extrusion guard; pressure advance later (blt-8pad).
6. Continuous motion with lookahead (blt-uofd, blt-03eq) - every move currently stops.
7. G-code needed by slicer output: M104/M109/M140/M190, M105, M106/M107, G92, M82/M83, M400, tolerant handling of unknown commands (currently errors).
8. CAN firmware for the toolhead board (blt-1x5e, ksk-11xe) - the user's printer has an EBB36 toolhead on CAN.
9. Printing from a file end to end (host process that runs a job, pause/cancel), then probing/bed mesh, input shaping.
