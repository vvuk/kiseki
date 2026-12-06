---
# ksk-6kxy
title: 'Two-device bring-up: an up-link delay of 20 ms or more underruns the enable''s hold segments (QueueUnderrun, Faulted)'
status: completed
type: bug
priority: normal
created_at: 2026-12-02T06:33:47Z
updated_at: 2026-12-06T19:09:57Z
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

## Summary of Changes

Cause, proved on the simulator: the start lead, not the clock-offset
bias. Enable's first move (`align`, the microstep alignment) sends two
segment requests per motor one after the other (14 on the CoreXY
printer), each waiting a round trip, while its lead was
`max(100 ms, 3 x req_cost x requests + 20 ms)` with `req_cost` starting
at 2 ms (an average learned only after a first move). With a 6 ms
up-link the sends took 83 ms of the 104 ms lead; at 20 ms they took
longer than the lead and the first streams underran. Symmetric 20/20 ms
links (no offset bias) failed the same way; the asymmetric 40/40 ms case
passed with a 1 s lead. The bean's note that a single Ender 3 survives a
40 ms up-link was wrong (the cited liveness test cycles `[6, 40]`, so a
single device got 6 ms): the Ender failed at 20 ms (underrun) and 40 ms
(`StartInPast`) too. Homing then failed the same way in the triggered
move (`StartInPast` with a 40 ms mainboard up-link: 100 ms lead against
the members' sequential segment requests).

Fix: a request now costs at least the least round trip measured to its
device (its clock model's `min_rtt`):
- `kiseki-machine` `machine.rs`: `Inner::start_lead` (per stream,
  `max(req_cost, rtt)` x requests x 3 + 20 ms), used by `run`;
- `kiseki-machine` `queue.rs`: the print-time queue's run start (one
  start request per motor) uses the same helper;
- `kiseki-host` `trigger.rs`: the triggered move's start lead is at least
  3 x the members' segments x their device's round trip + 20 ms.

Tests: `kiseki-machine` `tests/slow_uplink.rs`:
`two_devices_enable_with_a_slow_uplink_on_either` (the bean's table plus
[20,6], [20,20]; the slow cases then home X/Y and move) and
`single_board_enables_with_a_slow_uplink` (Ender 3 at 20 and 40 ms).
Docs: `docs/host-architecture.md` (the lead), `docs/rp2040.md` (the
40 ms limit note), `docs/development.md` (test layout).



Review 2026-12-06 fix round: finding 4 fixed: the start lead floors each request on the device's recent round trip (`ClockModel::recent_rtt`, the median of the newest 5 clock samples, never below the least) instead of the least round trip in the 64-sample window; test `uplink_slowing_after_enable_still_homes` (up-link 1 or 6 ms -> 40 ms one second before homing: faulted with the least round trip, homes and moves now) and the unit test `recent_rtt_follows_a_slower_link_and_ignores_one_outlier`. Limit (documented in docs/host-architecture.md): a slowdown within the last half second is not yet seen; the clock quality check may refuse while samples mix. Finding 5 (HeaterDeadline above about 80 ms with a heater on) documented, bean ksk-tsah.
