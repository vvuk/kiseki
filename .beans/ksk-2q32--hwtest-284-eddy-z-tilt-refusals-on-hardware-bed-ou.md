---
# ksk-2q32
title: 'hwtest 284: eddy Z tilt refusals on hardware: bed out of the reading window, coil unplugged mid-run (ksk-61mc)'
status: todo
type: task
created_at: 2026-12-06T22:10:32Z
updated_at: 2026-12-06T22:10:32Z
parent: ksk-jnvq
blocked_by:
    - ksk-oxkf
---

Closes: the eddy Z tilt refusal paths on hardware (ksk-61mc, docs/bed-probing-proposal.md 'Behaviour on fault').
Equipment: as hwtest 283.
Do: (1) turn one screw so the bed at its point is past the reading window (more than D from the homing point), G28, Z_TILT_ADJUST. (2) level, tilt by 0.5 mm, start Z_TILT_ADJUST and unplug the coil during the second pass's readings.
Expected: (1) refused before any correction, 'level by hand first', Z stays homed, Z never moved below lift. (2) refusal naming the probe error, the run's corrections undone, Z stays homed (or unhomed with the corrections listed if the undo failed); no Z motion during the readings.
