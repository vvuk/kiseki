---
# ksk-nutc
title: 'Eddy probe: first run on the Ender 3 (hardware tests 195, 190-194, 90-104)'
status: todo
type: task
created_at: 2026-12-01T20:12:25Z
updated_at: 2026-12-01T20:12:25Z
parent: ksk-ppoi
---

First hardware run of the eddy probe on the Ender 3 (SKR Mini E3 V3.0, coil board with 12 MHz CLKIN, own 3.3 V regulator, no I2C pull-ups, on EXP1.8 (SCL, PA9) / EXP1.6 (SDA, PA10), 100 kHz on the internal pull-ups; user-stated 2026-12-01), prepared on branch eddyprep (ksk-qp36). Order in docs/hardware-test-queue.md (eddy section). Needs the user at the printer.

- [ ] I2C waveform first: test 195 (internal pull-ups, 100 kHz)
- [ ] Wiring and chip: tests 90, 91
- [ ] Z facts with printers/ender3-hwtest.kdl: 191 (direction, rotation distance), 192 (Z disabled / reset)
- [ ] Fill the two PLACEHOLDERs in printers/ender3-eddy-hwtest.kdl (Z invert-direction, probe offset); check the user-stated rotation-distance 8
- [x] User decision: how an unhomed Z gets near the bed: guarded zjog of a typed distance (decided 2026-12-01; every Z step in one interactive session, Z session rule in the test queue)
- [ ] 190 first light, 93, 94, 193
- [ ] 95, 96 calibration
- [ ] 194 approach bounds on hardware; revisit the PROPOSED numbers (step 1 mm, ratio 0.5, plausibility span, home-max-approach 10 mm) with the measured coil
- [ ] 98, 97, 99, 100, 101, 102, 103, 104
- [ ] Raise Z position-max to the real travel after 97
