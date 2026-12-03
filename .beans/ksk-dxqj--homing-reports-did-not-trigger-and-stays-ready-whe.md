---
# ksk-dxqj
title: Homing reports 'did not trigger' and stays Ready when the device was halted from outside mid-approach
status: completed
type: bug
priority: normal
created_at: 2026-11-28T08:50:29Z
updated_at: 2026-12-03T07:08:03Z
---

Found in the sensorless fix round, confirmed pre-existing by the delta review (switch homing maps it to the same error). Device is safe and the axis stays unhomed, but the message is misleading and the machine shows Ready. Check the device state before reporting 'did not trigger'. Also the four delta-review minors in the sensorless work: latched drv_err message wording, comment on TPWMTHRS=0 left on a SpreadCycle stepper after a host crash, a test pinning the accel cap, decisions row naming hardware tests 138/139.


- [x] Check the device state before "did not trigger": motor short of its planned end faults the machine (switch, sensorless, eddy-probe homing)
- [x] Regression tests (tests/homing_halted.rs, eddy_probe.rs) and a pin for the healthy missed trigger
- [x] Docs and PROPOSED decisions row
- [ ] latched drv_err message wording (unclear which message; left)
- [x] Comment on TPWMTHRS=0 left on a SpreadCycle stepper after a host crash
- [ ] A test pinning the accel cap (unclear which cap; left)
- [x] Decisions row naming hardware test 138 (139 was already named)

## Summary of Changes

Homing no longer reports "did not trigger" when a device stopped the motors short of the planned end (halted from outside). The approach faults the machine (Faulted, homing lost, every device halted) with a message naming the stopped device(s). Switch, sensorless and eddy-probe homing share `ended_early`/`halted_approach` in homing.rs. The eddy-probe step previously continued and homed after such a halt; now it faults. Fix round: each device named once; Z tilt and bed-mesh probe descents (ztilt.rs probe_descent) use the same check ("probing: ..."); eddy message "homing Z"; docs and the decisions row narrowed to a device that drives a motor of the approach. A halt of a sensor-only device is a known limit (wrong message only), tracked in ksk-2qdz.


## Summary of Changes
Closed in the stale-bean review 2026-12-02 (user approved): the work is done; remaining items are hardware tests (hwtest beans) or split elsewhere (ksk-e8bj's vcan test -> ksk-wfxv; ksk-dxqj sensor-only -> ksk-2qdz; ksk-qec4 slice 5 -> ksk-64cy; ksk-z4ke done by ksk-aqh1).
