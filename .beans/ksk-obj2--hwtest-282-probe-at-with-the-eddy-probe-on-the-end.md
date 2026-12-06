---
# ksk-obj2
title: 'hwtest 282: probe-at with the eddy probe on the Ender 3 (ksk-owpg)'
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
Setup: daemon running, X Y Z homed, bed at room temperature.
Do: kiseki-cli probe-at at the homing point and two far corners, five times each; BED_MESH_CALIBRATE; compare.
Expected: kind eddy; z at the homing point within 0.02 mm of 0; each point's five values within sample-tolerance; z at the corners within 0.02 mm of the mesh's values there; the toolhead never goes below the probing lift (watch Z in the status).
