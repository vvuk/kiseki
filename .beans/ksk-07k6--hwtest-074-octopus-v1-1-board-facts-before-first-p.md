---
# ksk-07k6
title: "hwtest 074: Octopus V1.1: board facts before first power-up"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 74 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 74" or "#74" mean this bean).

Implementation: ksk-ehqh

- [ ] **Closes:** UNVERIFIED items of `configs/boards/btt-octopus-v1.1*.board.kdl`
  (bean ksk-ehqh).
- **Equipment:** magnifier, multimeter, board unpowered (then 24 V on the
  main input only, no loads).
- **Do:** read the MCU marking (pick the variant file: f446/f429/f407/h723)
  and the crystal Y1 marking (12 MHz assumed; unverified for the H723
  build). Measure PB7 to 3.3 V and to GND (R190/R51 fitted?). With the
  stock firmware erased or the board in DFU (all pins hi-Z), measure each
  heater (BED-OUT, HE0..HE3) and fan (FAN0..FAN5) output: off. Note the
  bootloader the board shipped with (SD card: does a 32 KiB / 128 KiB
  offset image boot?). With the board unpowered by main input and the
  MCU in reset/DFU (pins hi-Z), power the logic and measure the EN pin of
  every driver socket to 3.3 V and GND: especially MOTOR3's EN (PA0),
  where R188 (10K pull-up place) is marked NC on sheet 5 and R5 (sheet 1)
  is the only pull-up. Also measure R51/R190 and R189 (PB6) fitted or not,
  read the BL TOUCH header against the schematic order (1 PB7, 2 GND,
  3 PB6, 4 5V, 5 GND), and the CD4504B heater-gate output level with a
  gate input driven high (non-inverting assumed).
- **Expected:** every socket EN reads about 3.3 V at reset, MOTOR3
  included (an unfitted/floating line means a module in MOTOR3 can enable
  at reset: stop and fit a pull-up); chip and crystal match the chosen
  file; BL TOUCH order as listed; chip and crystal match the chosen file; PB7 floats (no
  external pull); every output off with its gate pin undriven (gate
  pull-downs per schematic). Then, with Kiseki firmware once it exists,
  driving each gate high turns its output on (active-high).
