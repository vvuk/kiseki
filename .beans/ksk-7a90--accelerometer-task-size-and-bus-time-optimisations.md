---
# ksk-7a90
title: 'Accelerometer task: size and bus-time optimisations (shared task +0.6 KiB, LIS2DW12 burst FIFO reads)'
status: todo
type: task
created_at: 2026-12-09T06:14:01Z
updated_at: 2026-12-09T06:14:01Z
---

Optimisation ideas parked by ksk-bthe (docs/resonance-measurement-proposal.md section 17):
- The shared accel_task (AccelChip register lists built at run time, kind/rate checks, start discard) costs about 600 B on the ADXL345 images; the EBB36 eddy + accelerometer image has 1 532 bytes left of its 95 % budget. Static register lists per (rate, range) or a smaller Regs could claw some back.
- The LIS2DW12 rolls its output address back to 0x28 after 0x2D (DS11811 Rev 9 section 5.3 p. 23), so a poll's n FIFO samples could be read in one 1 + 6n byte transaction instead of n 7-byte ones (less set-up per entry). Needs the per-entry read tick (AccelBatch timing) to be derived from one transfer; only worth it if hwtest 350 shows the per-transfer set-up matters.
