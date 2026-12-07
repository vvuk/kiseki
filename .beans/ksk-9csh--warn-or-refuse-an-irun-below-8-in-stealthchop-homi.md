---
# ksk-9csh
title: Warn or refuse an IRUN below 8 in StealthChop (homing current, StealthChop steppers)
status: todo
type: task
priority: low
created_at: 2026-12-07T06:49:44Z
updated_at: 2026-12-07T06:49:44Z
---

Review of ksk-k5sd (finding 7): TMC2209 Rev. 1.09 p. 42: 'With StealthChop, ensure that IRUN is in the range 8 to 31.' A low homing current= (e.g. 0.15 A on 0.11 Ohm: CS 4) is accepted and switched into StealthChop; the setup path for StealthChop steppers does the same. Add a config-time warning or refusal (kiseki-config, where the sense resistor and the current are known), or let current_setting prefer vsense 1 to keep CS >= 8 where possible.

- [ ] decide warning or refusal
- [ ] implement with tests, docs/config.md and docs/tmc2209.md
