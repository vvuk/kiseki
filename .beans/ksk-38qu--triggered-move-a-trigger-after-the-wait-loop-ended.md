---
# ksk-38qu
title: 'Triggered move: a trigger after the wait loop ended reaches a motor device already disarmed (StopUnconfirmed)'
status: todo
type: bug
priority: normal
created_at: 2026-12-03T04:33:16Z
updated_at: 2026-12-02T12:00:00Z
---

From the ksk-94fx review (2026-12-02, point 5), by code reading only; seen once in 16 probe homings on hardware (Ender 3, SKR + Eddy USB) as 'StopUnconfirmed([0])'.

kiseki-host trigger.rs: the wait loop ends at planned end + settle once no member moves; the disarm then goes to the motor devices first and the sensor device last. A sensor that crosses its threshold in that gap (an eddy probe resting at the trigger height, by noise) fires, the relay's stop reaches a motor device with no arming left, and the report says the trigger fired with no real stop recorded. ksk-94fx made the probe approach accept this when every member had finished its step; the race itself is still there for every caller (switch endstop, z-tilt, mesh probing).

- [ ] Confirm on hardware: the stop-path detail logged when the at-rest branch is taken (trigger instant against the motion end and the motor device's disarm reply; whether the Triggered event arrived during the wait)
- [ ] Fix direction: disarm the sensor device first (then no trigger can fire after the motor devices are disarmed), or decide the outcome from the disarm acks in that order
- [ ] Simulator test that places a trigger in the gap

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 216 (ksk-j85s, completed)
