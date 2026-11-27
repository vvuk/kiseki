---
# ksk-icy8
title: 'Printer config: free stepper names with explicit axis/role mapping in kinematics'
status: todo
type: task
created_at: 2026-11-27T07:06:00Z
updated_at: 2026-11-27T07:06:00Z
---

User decision 2026-11-26: steppers get any name; the kinematics node lists which steppers drive which role (e.g. corexy a/b belts, z motors). Replaces the current rule that steppers are named after axes (x, y, z, z1...). Endstop/limits/homing placement to follow from the mapping. Update kiseki-config, kiseki-machine, example printers, docs/config.md, docs/decisions.md.
