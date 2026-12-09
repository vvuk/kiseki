---
# ksk-qizk
title: 'hwtest 350: Sovol Zero toolhead over CAN at 1600 Hz for 120 s: rate, no overflow, no lost batch, CAN load, clock model'
status: todo
type: task
created_at: 2026-12-09T06:12:33Z
updated_at: 2026-12-09T06:12:33Z
parent: ksk-klkn
blocked_by:
    - ksk-37vn
---

Closes: the LIS2DW12 at its highest rate (1600 Hz) over the Zero toolhead's CAN link: the same batch traffic as the ADXL345 at 1600 Hz on the EBB36 (hwtest 303: 200 batches/s, 10 classic frames each, about 25 % of a 1 Mbit/s bus in the model), here through the H750 main board's CAN bridge when the host reaches the toolhead that way.
Equipment: Sovol Zero, toolhead image with the LIS2DW12 (ksk-iwoq), host on the toolhead's CAN bus (a USB CAN interface or the H750 bridge, ksk-px0s).
Setup: stream 1600 Hz, ±16 g, 120 s (the device's limit), toolhead at rest; candump or a bus-load tool on the interface.
Do: record every batch; fit the real rate (AccelStream::fit); count FIFO overflow flags, index gaps and dropped counts; measure the CAN bus load; log the toolhead clock model's uncertainty through the stream; record the fit residuals and the largest lag.
Expected: measured rate within a few % of 1600 Hz (the datasheet gives no ODR tolerance: record it); zero overflow flags, zero gaps; CAN load about 25 % (+ keepalives) at 1 Mbit/s; last batch TimeLimit at 120 s; clock model uncertainty under the 350 µs limit (record the maximum). Through the bridge: the same, and record what the bridge adds to the batch latency.
Implementation: ksk-bthe, ksk-iwoq
