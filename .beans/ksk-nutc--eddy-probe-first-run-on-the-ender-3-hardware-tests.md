---
# ksk-nutc
title: 'Eddy probe: first run on the Ender 3 (hardware tests 195, 190-194, 90-104)'
status: scrapped
type: task
priority: normal
created_at: 2026-12-01T20:12:25Z
updated_at: 2026-12-04T01:46:56Z
parent: ksk-ppoi
---

First hardware run of the eddy probe on the Ender 3 (SKR Mini E3 V3.0, coil board with 12 MHz CLKIN, own 3.3 V regulator, no I2C pull-ups, on EXP1.8 (SCL, PA9) / EXP1.6 (SDA, PA10), 100 kHz on the internal pull-ups; user-stated 2026-12-01), prepared on branch eddyprep (ksk-qp36). Order in docs/hardware-test-queue.md (eddy section). Needs the user at the printer.

- [ ] I2C waveform first: test 195 (internal pull-ups, 100 kHz)
- [ ] Wiring and chip: tests 90, 91
- [ ] Z facts with printers/ender3-hwtest.kdl: 191 (direction, rotation distance), 192 (Z disabled / reset)
- [x] User decision: how an unhomed Z gets near the bed: guarded zjog of a typed distance (decided 2026-12-01; every Z step in one interactive session, Z session rule in the test queue)
- [x] User decision: how an unhomed Z gets near the bed: guarded zjog of a typed distance (decided 2026-12-01; every Z step in one interactive session, Z session rule in the test queue)
- [ ] 190 first light, 93, 94, 193
- [ ] 95, 96 calibration
- [ ] 194 approach bounds on hardware; revisit the PROPOSED numbers (step 1 mm, ratio 0.5, plausibility span, home-max-approach 10 mm) with the measured coil
- [ ] 98, 97, 99, 100, 101, 102, 103, 104
- [ ] Raise Z position-max to the real travel after 97

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 090 (ksk-tt7q, todo)
- hwtest 091 (ksk-mvdz, todo)
- hwtest 092 (ksk-gnmt, todo)
- hwtest 093 (ksk-qu1c, todo)
- hwtest 094 (ksk-poe0, todo)
- hwtest 095 (ksk-kkee, todo)
- hwtest 096 (ksk-p9zv, completed)
- hwtest 097 (ksk-7a2b, todo)
- hwtest 098 (ksk-4zed, todo)
- hwtest 099 (ksk-0pno, todo)
- hwtest 100 (ksk-t3es, todo)
- hwtest 101 (ksk-3o98, todo)
- hwtest 102 (ksk-7tiz, todo)
- hwtest 103 (ksk-v30n, todo)
- hwtest 104 (ksk-rsqz, todo)
- hwtest 190 (ksk-o1yy, todo)
- hwtest 191 (ksk-fbkj, completed)
- hwtest 192 (ksk-hcwm, todo)
- hwtest 193 (ksk-cwj1, completed)
- hwtest 194 (ksk-r41k, todo)
- hwtest 195 (ksk-09w7, todo)

## Reasons for Scrapping

The EXP1 bare-coil probe wiring and its config `ender3-eddy-hwtest.kdl` are gone (user decision 2026-12-03, ksk-67cr): the printer probes with the BTT Eddy USB (`configs/printers/ender3-skr-mini-eddy.kdl`). This test only makes sense for the coil on EXP1.8/EXP1.6.
