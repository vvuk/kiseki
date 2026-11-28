---
# ksk-dxqj
title: Homing reports 'did not trigger' and stays Ready when the device was halted from outside mid-approach
status: todo
type: bug
created_at: 2026-11-28T08:50:29Z
updated_at: 2026-11-28T08:50:29Z
---

Found in the sensorless fix round, confirmed pre-existing by the delta review (switch homing maps it to the same error). Device is safe and the axis stays unhomed, but the message is misleading and the machine shows Ready. Check the device state before reporting 'did not trigger'. Also the four delta-review minors in the sensorless work: latched drv_err message wording, comment on TPWMTHRS=0 left on a SpreadCycle stepper after a host crash, a test pinning the accel cap, decisions row naming hardware tests 138/139.
