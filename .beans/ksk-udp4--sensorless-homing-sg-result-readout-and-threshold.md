---
# ksk-udp4
title: 'Sensorless homing: SG_RESULT readout and threshold tuning helper'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T08:13:47Z
updated_at: 2026-12-06T20:40:32Z
---

Read SG_RESULT (0x41, TMC2209 Rev. 1.09 p. 29) while moving at the homing speed to suggest SGTHRS (datasheet 11.2, p. 59: half the lowest value before stall). Socket lines need a quiet device, so on the Octopus this needs ksk-exc3 or a stop-and-read loop. Follow-up of blt-mupm.
