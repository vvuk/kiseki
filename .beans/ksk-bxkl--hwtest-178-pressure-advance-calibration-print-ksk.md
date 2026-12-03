---
# ksk-bxkl
title: "hwtest 178: Pressure advance: calibration print (ksk-flk6, OPEN)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 178 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 178" or "#178" mean this bean).

Implementation: ksk-flk6

Equipment: the printer, filament. No tuning pattern generator exists
(bean ksk-3f6m).

- [ ] Print a 100 mm line set at alternating 20 and 100 mm/s (20 mm
  slow, 60 mm fast, 20 mm slow), one line per value, with
  `SET_PRESSURE_ADVANCE ADVANCE=<v>` before each line: 0 to 0.1 in steps
  of 0.01 for a direct drive, 0 to 1 in steps of 0.1 for a bowden tube.
  Expected: at 0 the line is thin after speeding up and fat after slowing
  down; one value gives an even line. Record that value.
- [ ] Print a 20 mm cube with sharp corners with that value: corners are
  neither bulged nor thin. Record against a cube printed with advance 0.
- [ ] Listen for the extruder skipping at the ends of accelerations with
  the chosen value; if it does, the move limits are too high for the
  extruder (`max-velocity`, `max-accel` in `extruder`): record them.
- [ ] Retractions: no extra stringing or gaps compared with advance 0
  (retractions are not advanced). Retractions run below
  `max-extrude-only-velocity` while advance is on (Ender example at 0.05:
  35.2 of 40 mm/s); if stringing gets worse, record it and the limit.
