---
# ksk-8a9j
title: "hwtest 185: Cubic segments and the queued-time guarantee on hardware (ksk-s9ay)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 185 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 185" or "#185" mean this bean).

Implementation: ksk-s9ay

The segment fit (corner tolerance tied to the merge tolerance, cubic fit
of dense stretches; `docs/motion.md` "Cubic fit of dense stretches") has
run on the simulator only. The firmware has always accepted order-3
segments (the evaluator's `d3`), but no print stream with cubic segments
has played on a board. Default image on the SKR Mini E3 V3.0, drivers off.

- [ ] `kiseki-device --serial PATH bench stream --profile b` (recorded print
  segments of `configs/printers/test-print.gcode`, now about 14 % cubic on the
  Ender example): expected no fault, the final position check bit-exact,
  motion tick cost within the burst image's budget (`fw/README.md`); record
  the tick cost next to the last measurement without cubic segments.
- [ ] The same with `--config-node 'firmware { step-output "timed" }'` (bench image): expected no
  `INTERNAL_STEPS_LOST`, no late steps beyond the earlier runs.
- [ ] With a printer printing (after #176): `print configs/printers/test-print.gcode`
  reports every device's least queued motion at or above 100 ms; record
  it and the segment count per device with `--sim` for comparison.
