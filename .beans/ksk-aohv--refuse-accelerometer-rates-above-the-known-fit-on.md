---
# ksk-aohv
title: Refuse accelerometer rates above the known fit on CAN
status: todo
type: task
priority: low
created_at: 2026-12-07T05:49:52Z
updated_at: 2026-12-07T05:49:52Z
parent: ksk-2xzs
---

**The user decided on 2026-12-06 not to build this now.** The decision is recorded in ksk-52un (and docs/resonance-measurement-proposal.md section 10, item 11).

Option (b): refuse on CAN the accelerometer rates above the known fit, so that a measurement cannot fill its device's CAN path and get every queued move refused (machine fault "clock model too poor").

Where the refusal could live: the config (in place of today's warning), the measurement's pre-flight, or the device (kiseki/accel/cfg).

Cost: 3200 Hz would be unavailable on CAN although user decision 4 made it available.

Figures (simulator's CAN model): 3200 Hz on 1 Mbit/s and 1600 Hz on 500 kbit/s fill the path and fault; 1600 Hz on 1 Mbit/s fits (moves run, no sample lost).

Slice 5's hardware test of the real CAN path should come first: the simulator's model is deliberately pessimistic (two frame times per frame), so which rates really fit is not known.
