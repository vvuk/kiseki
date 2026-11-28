---
# ksk-9dz8
title: 'Sensorless homing: optional reduced homing run current'
status: todo
type: feature
created_at: 2026-11-28T08:35:19Z
updated_at: 2026-11-28T08:35:19Z
---

Sensorless homing hits the frame at the full print run current (twice on the retry path). Add an optional `homing-current` for the stall stepper (applied with the StealthChop switch, restored after). Datasheet Rev. 1.09 11.4 (p. 59): the current influences the SGTHRS threshold, so the threshold must be tuned at the homing current and the current must not change between tuning and homing. Consider refusing `stall=` on a Z axis with a SpreadCycle driver (it would be released for the switch and could drop). From the review of blt-mupm (m5).
