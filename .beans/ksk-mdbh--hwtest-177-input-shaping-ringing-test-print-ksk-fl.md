---
# ksk-mdbh
title: "hwtest 177: Input shaping: ringing test print (ksk-flk6, OPEN)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 177 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 177" or "#177" mean this bean).

Implementation: ksk-flk6

Equipment: the printer, filament, calipers. No measurement tool exists
(bean ksk-2xzs), so the frequency is read off a print.

- [ ] Print a thin-walled square tower (one perimeter, 100 mm/s outer
  wall, acceleration 3000 mm/s^2 or the printer's limit, square corner
  velocity 5) with no shaper. Measure the ripple spacing `d` after a
  corner on the X faces and the Y faces: `f = v / d` (speed over spacing).
  Record both frequencies.
- [ ] Set `input-shaper "mzv" frequency=<f>` per axis and print again.
  Expected: the ripple after corners is gone or clearly weaker on both
  faces; corners are slightly rounder. Record photographs side by side.
- [ ] Repeat with `zv` and `zvd` at the same frequencies; record which
  leaves the least ripple and the corner rounding of each.
- [ ] Set the shaper 20 % off frequency: expected visible ripple again
  with `zv`, less with `zvd` (simulator figures at 10 % error: 15.6 %,
  8.5 % and 2.4 % residual for zv, mzv, zvd).
