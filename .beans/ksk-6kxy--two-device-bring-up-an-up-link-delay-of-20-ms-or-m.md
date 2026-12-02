---
# ksk-6kxy
title: 'Two-device bring-up: an up-link delay of 20 ms or more underruns the enable''s hold segments (QueueUnderrun, Faulted)'
status: todo
type: bug
created_at: 2026-12-02T06:33:47Z
updated_at: 2026-12-02T06:33:47Z
---

Found by the ksk-ah7s review (experiment `rv_corexy40.rs`, same result on the branch and on its parent, so it predates ksk-ah7s and does not involve `kiseki/host/alive`).

Reproduction: the CoreXY simulator printer with two devices (`configs/sim/corexy-4z-ebb36.kdl`: USB mainboard plus the EBB36 CAN toolhead), default timeouts, `Machine::start` then `enable()`, `SimOptions::delay_up` set per device (main, tool):

| delay_up (ms) | result |
|---|---|
| [6,6], [0,0], [3,12] | Ready |
| [6,20], [6,30], [6,40] | the tool latches `QueueUnderrun` (Motor(0), the extruder); "segment 1 rejected: Faulted" |
| [40,6], [40,40] | the main device latches `QueueUnderrun` on z-rear-left |

A single-board Ender 3 survives a 40 ms up-link (the ksk-ah7s liveness test uses 6 and 40 ms).

So on a multi-device printer an up-link delay of 20 ms or more on either device makes the hold segments that `enable` sends underrun, and bring-up ends Faulted. Suspected causes, unproven: the enable stream's lead time is shorter than the per-segment request round trips (one request and reply per segment per motor, sequential), or the clock offset is biased by the asymmetric delay (half the up/down difference), so the segments' start ticks are in the past on the device.

Why it matters: `docs/rp2040.md` assumed relay delays of 40 ms are survivable for the host-relay design (a probe on a second device); slow CAN adapters have the same problem.

To do: find the enable stream's lead time and the clock-offset bias under asymmetric delay; fix; add a regression test over `delay_up` in {20, 40} ms on two devices (the single-device test does not catch it).
