---
# ksk-lb6k
title: Fan linked to motor enable (electronics-bay controller fan)
status: todo
type: task
priority: normal
created_at: 2026-11-28T07:00:46Z
updated_at: 2026-11-30T22:09:21Z
parent: ksk-q0p2
---

Voron-style controller fans run while any stepper driver is enabled (plus a delay after release). Fans today are plain (M106 P<n>) or heater-linked (heater + on-above). Add a fan link to driver enable state, host side (device enforcement optional). Found by ksk-ximf: printers/trident-octopus-ebb36.kdl uses a plain fan on Octopus FAN2.
