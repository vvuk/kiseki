---
# ksk-aqmw
title: Device check of GCONF/CHOPCONF bits that must not change on an enabled motor
status: todo
type: task
priority: low
created_at: 2026-12-07T06:49:44Z
updated_at: 2026-12-07T06:49:44Z
---

Review of ksk-k5sd (finding 4): on an enabled idle motor the device accepts any value in the retune registers (allow-list only stops VACTUAL and OTP writes). A host bug could still change CHOPCONF MRES (rotor jump), vsense or TOFF, or GCONF shaft, mstep_reg_select, internal_Rsense, I_scale_analog (current source changed: overcurrent with external sense resistors) on an energised motor. A device-side mask check in LinkCore::driver_request (compare against the last value written while released, or simply refuse writes that change those bits while enabled) costs a few masks and no wire change. docs/tmc2209.md 'Changing the drive of an enabled motor' names this bean.

- [ ] decide the rule (refuse a change of those bits while enabled) and where the reference value comes from
- [ ] fw-core check and tests
- [ ] docs/tmc2209.md
