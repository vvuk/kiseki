---
# ksk-4i20
title: 'hwtest 258: pressure-advance tower macro on the Ender 3'
status: todo
type: task
priority: normal
created_at: 2026-12-04T06:29:48Z
updated_at: 2026-12-04T06:31:11Z
parent: ksk-0juz
blocking:
    - ksk-3f6m
---

Closes: the `PA_TOWER` macro (ksk-iimw) and tower-based pressure-advance tuning (ksk-3f6m) on real hardware.

Implementation: ksk-iimw (also ksk-3f6m)

Equipment: the Ender 3 (SKR Mini E3 V3.0, Eddy USB, bowden), PLA, the daemon with `configs/printers/ender3-skr-mini-eddy.kdl`.

Setup: daemon running; `kiseki-cli console`. Heat and home: `M140 S60`, `M104 S200`, `G28`, `M190 S60`, `M109 S200`.

- [ ] `print --run PA_TOWER START=0 END=1` (defaults: 40 mm square, 40 mm tall, 0.2 mm layers, 40 mm/s). Expected: a prime line 5 mm in front of the tower first, then the job shows `printing` with progress rising by layer and ends `done`; one even wall, layers bonded, the first layer stays on the bed (single wall, no brim); no extruder skipping.
- [ ] Pause and resume once mid-tower: the tower goes on from the same layer.
- [ ] After the job: `M114`, then `G1 E1`: positioning absolute and extrusion as before the tower (its `M83` not leaked).
- [ ] Read the height with the sharpest corners: PA = START + (END - START) * (h - LAYER) / (LAYER * (layers - 1)), `layers` from the final ECHO (defaults: (h - 0.2) / 39.8). Record height and value; print a second tower over a narrower range around it and record.
- [ ] Record whether the toolhead stops at layer changes (expected: one stop at the first advance change from 0, then none).

Results: none yet.
