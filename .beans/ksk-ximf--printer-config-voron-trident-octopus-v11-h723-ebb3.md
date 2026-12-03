---
# ksk-ximf
title: 'Printer config: Voron Trident (Octopus V1.1 H723 + EBB36 on CAN, Pi 5 host)'
status: completed
type: task
priority: normal
created_at: 2026-11-27T23:59:13Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-ppoi
---

Write printers/voron-trident.kdl once the EBB36 CAN firmware and the Octopus firmware exist: btt-octopus-v1.1-h723 (A/B on MOTOR0/1, Z on MOTOR2_1/MOTOR3/MOTOR4 or similar, bed BED-OUT with TB, chamber thermistor, controller/exhaust fans, RGB neopixel, PS-ON), EBB36 toolhead (E, hotend, part fan, X/Y endstops, probe). Driver currents by VREF until ksk-4jsr.

## Progress (builder, 2026-11-28)

- [x] printers/trident-octopus-ebb36.kdl (name differs from the plan above: board pair in the name, like corexy-4z-ebb36)
- [x] sim print runs; test heated_print_on_the_trident_example (kiseki-gcode tests/print.rs)
- [x] gap beans: ksk-o3tw (Z tilt), ksk-lb6k (controller fan), ksk-qlgv (LEDs), ksk-7dhw (32 microsteps queue guarantee); existing: ksk-mted, ksk-ttnj, ksk-jlm3, ksk-pg52, ksk-no9u, ksk-b255
- [x] docs: config.md, decisions.md (PROPOSED), hardware tests 132-135
- [ ] review and landing

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 132 (ksk-03vg, todo)
