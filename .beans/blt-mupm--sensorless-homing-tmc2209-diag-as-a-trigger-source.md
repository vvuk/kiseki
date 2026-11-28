---
# blt-mupm
title: 'Sensorless homing: TMC2209 DIAG as a trigger source'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-27T00:13:08Z
updated_at: 2026-11-28T07:52:22Z
parent: blt-ekw6
---

StallGuard4 (SGTHRS 0x40, TCOOLTHRS 0x14, SG_RESULT 0x41; datasheet Rev. 1.08 chapter 11, pp. 29, 58-59) raises DIAG, which on the SKR Mini E3 V3.0 reaches the endstop inputs only through the X/Y/Z/E0-DIAG jumpers (board file). Trigger side already exists (digital input condition). Needs: host config of SGTHRS/TCOOLTHRS via the driver register bus, the board file's diag/jumper facts in the printer config, a homing move at a velocity where StallGuard works, and a hardware test. Clean-room: datasheet only.
