---
# ksk-84k5
title: 'hwtest 294: eddy readings while moving vs stationary, no false guard stop (Ender) (ksk-3mdo)'
status: todo
type: task
created_at: 2026-12-07T04:42:48Z
updated_at: 2026-12-07T04:42:48Z
parent: ksk-jnvq
blocked_by:
    - ksk-3mdo
    - ksk-obj2
---

Closes: the assumption of the eddy travel guard that readings taken while the toolhead moves at the probing speed equal stationary ones within a few hundredths of a mm (docs/eddy-travel-guard-proposal.md question 4), and that a normal bed's features (sheet edge, clips, magnets under the sheet) do not stop a guarded travel.
Implementation: ksk-3mdo
Equipment: Ender 3 with the Eddy USB (configs/printers/ender3-skr-mini-eddy.kdl), calibrated, the spring steel sheet on.
Setup: X Y Z homed, bed level by hand (probe-at at four corners within 0.3 mm).
Do: (a) at Z scan-height 2.5, stream the coil (kiseki-cli eddy stream or the monitor) while moving the coil across the mesh area at 50 mm/s along four lines (two in X, two in Y), then take stationary readings (probe-at) at ten points on those lines. (b) probe-at at the four corners and the middle, and over a clip and the sheet's edge if the coil can reach them (VERIFY each point stays inside the X/Y limits).
Expected: (a) the moving readings at each stationary point within 0.03 mm of the stationary reading; no reading jumps over 0.1 mm away from the sheet edge. (b) no 'travel stopped by the eddy travel guard' on a level bed (the guard height is 1.145 mm on every move since the review of ksk-hmok: 0.355 mm below the closest reading probe-at accepts, 1.5 mm; record any stop and where); far readings over the edge are not a stop. Record the deviations.
(c) (slice 2, ksk-hmok) with the head lifted to Z 10 before each probe-at of (b), and a G28 Z from each corner: no guard stop of the Z descent to scan-height or of the homing move to the xy-position either.
