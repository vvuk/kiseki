---
# ksk-thp5
title: 'fw-stm32: own lateness site for the accelerometer task'
status: todo
type: task
created_at: 2026-12-07T17:24:50Z
updated_at: 2026-12-07T17:24:50Z
---

The ADXL345 hand-off (fw/kiseki-fw-stm32/src/adxl345.rs) takes the link lock at site Other: a new site would have changed SITES/NAMES in every image (slice 5 kept images without the sensor byte-identical). Add a cfg-gated site if hardware lateness attribution needs to tell it apart (hwtest 306).

Also for hwtest 306: the task is in main's `join` tree, so its 1 ms idle timer and 6 us pop-gap timers re-poll the CAN, status and eddy futures (and theirs re-poll it), stream or not. If the thread-mode share shows it, spawn it as its own embassy task or wake it by a signal from L instead of the 1 ms timer.
