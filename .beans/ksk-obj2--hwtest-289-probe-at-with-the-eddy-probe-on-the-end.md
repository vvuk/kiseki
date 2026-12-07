---
# ksk-obj2
title: 'hwtest 289: probe-at with the eddy probe on the Ender 3 (ksk-owpg)'
status: todo
type: task
created_at: 2026-12-06T22:10:31Z
updated_at: 2026-12-06T22:10:31Z
parent: ksk-jnvq
blocked_by:
    - ksk-owpg
---

Closes: the eddy branch of measure_bed on hardware (ksk-owpg, docs/bed-probing-proposal.md).
Equipment: Ender 3, SKR Mini E3 V3.0, Eddy coil as the Z endstop (configs/printers/ender3-skr-mini-eddy.kdl), calibrated; feeler gauge.
Setup: the config as committed (its `probing { scan-height 2.5 }`: readings at 2.5 mm, inside the calibration for a bed up to 1 mm higher or lower than at the homing point; no `bed-mesh` node). Daemon running, X Y Z homed, bed at room temperature.
Do: kiseki-cli probe-at at the homing point (nozzle X157.5 Y127.5: the coil at the Z homing xy-position 117.5 117.5) and two far corners (e.g. nozzle X60 Y30 and X235 Y225: the coil at X20 Y20 and X195 Y215; VERIFY the coil is over the spring steel sheet), five times each. Then, at each of the three reported probe X/Y (`probe at X.. Y..`), move the nozzle there (G0 X.. Y..) and jog Z down until a feeler gauge of known thickness t (0.5 mm or more: Z stops at position-min 0) drags under the nozzle; note Z - t.
Expected: kind eddy; z at the homing point within 0.02 mm of 0; each point's five values within 0.02 mm of each other; at each point z agrees with the feeler-gauge Z - t within 0.05 mm (the gauge's resolution; at the homing point Z - t within 0.05 mm of 0); the toolhead never goes below 2.5 mm during probe-at (watch Z in the status); no refusal ("above/below the calibrated range") unless the bed is more than 1 mm off at a corner, and then the message says so.
