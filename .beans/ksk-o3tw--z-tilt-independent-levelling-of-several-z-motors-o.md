---
# ksk-o3tw
title: 'Z tilt: independent levelling of several Z motors on one axis'
status: in-progress
type: feature
priority: normal
created_at: 2026-11-28T07:00:46Z
updated_at: 2026-11-28T17:05:29Z
parent: ksk-ppoi
---

Several Z steppers map to one role and always move together (kinematics z "a" "b" "c"). A Voron Trident (3 Z) or 2.4 (4 Z) needs a probe-and-correct pass: probe at points near each lead screw, move each Z motor alone by the computed correction (per-motor moves outside the kinematics), then re-home Z. Needs: per-stepper relative moves on one axis, probe points / lead-screw positions in config, a G-code (Z_TILT-like / G34). Found by ksk-ximf (printers/trident-octopus-ebb36.kdl).
