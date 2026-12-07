---
# ksk-r40a
title: 'hwtest 299: eddy travel guard on the Z descent and the homing move (Ender 3, Eddy USB) (ksk-hmok)'
status: todo
type: task
created_at: 2026-12-07T08:47:26Z
updated_at: 2026-12-07T08:47:26Z
parent: ksk-jnvq
blocked_by:
    - ksk-hmok
    - ksk-obj2
---

Closes: slice 2 of the eddy travel guard on hardware (ksk-hmok, docs/eddy-travel-guard-proposal.md 'As built: slice 2'): the guarded Z descent to scan-height and eddy Z homing's guarded move to the Z xy-position, relayed from the Eddy USB to the SKR.
Implementation: ksk-hmok
Equipment: Ender 3, SKR Mini E3 V3.0, Eddy USB as the Z endstop (configs/printers/ender3-skr-mini-eddy.kdl, guard defaults), calibrated; feeler gauges or paper; a 1.5 mm steel shim or flat steel piece (a raised metal surface the coil sees).
Setup: X Y Z homed.
Do: (A, the descent) G0 Z10, move the head so the coil is over a free spot of the sheet (for example nozzle X160 Y60, coil X120 Y50), lay the steel piece there under the coil, then kiseki-cli probe-at at a point 30 mm further in +Y (so the descent happens over the piece). (B, the homing move) remove the piece; G0 X200 Y127.5 Z2 (the coil 2 mm over the sheet; the homing move's guard height is 1.145 mm, so over the 1.5 mm piece it reads 0.5); lay the piece on the sheet under the coil's path to the homing point (coil from X160 to X117.5 at Y117.5, e.g. at X135 Y117.5); G28 Z. (C) with the head at Z 0.5 over the bed (G0 Z0.5 at X150 Y100), G28 Z: it lifts first, then moves.
Expected: (A) refused with 'travel stopped by the eddy travel guard' and 'while Z went down to the scan height Z2.5', stopped at a Z about 1.2 mm above the piece's top (the descent's guard height 1.19 mm), X/Y not moved, Z lifted; (B) Z homing fails with 'on the way to the Z homing point', the nozzle clear of the piece, X, Y and Z not homed ('Homing failed after it had moved, so X, Y and Z are not homed'), the machine Ready; (C) Z homing succeeds with a lift before the move (the head does not travel at Z 0.5). Record the stop latencies in the messages and compare with the simulator's 3.7 ms. Remove the piece.
