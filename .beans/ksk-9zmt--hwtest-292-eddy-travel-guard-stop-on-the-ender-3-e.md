---
# ksk-9zmt
title: 'hwtest 292: eddy travel guard stop on the Ender 3 (Eddy USB, relayed) (ksk-3mdo)'
status: todo
type: task
created_at: 2026-12-07T04:42:48Z
updated_at: 2026-12-07T04:42:48Z
parent: ksk-jnvq
blocked_by:
    - ksk-3mdo
    - ksk-hmok
    - ksk-obj2
---

Closes: the eddy travel guard's stop on hardware (ksk-3mdo, docs/eddy-travel-guard-proposal.md 'As built: slice 1'): the relayed stop of the X/Y motors on the SKR by the coil on the Eddy USB.
Implementation: ksk-3mdo
Equipment: Ender 3, SKR Mini E3 V3.0, Eddy USB as the Z endstop (configs/printers/ender3-skr-mini-eddy.kdl), calibrated; feeler gauge or a sheet of paper.
Setup: the config as committed (probing speed 50, scan-height 2.5: guard height 1.145 mm on every X/Y move with the default guard-slope 2.5 %, since the review of ksk-hmok; slice 1 had 0.75 mm). X Y Z homed. Then, with the motors released (M84) and nothing else changed, raise the bed at the front-left corner by turning its knob so that the bed there is about 2 mm higher than at the homing point (check with probe-at before turning: note z at nozzle X60 Y30), then G28 again.
Do: kiseki-cli probe-at 60 30 (the coil travels from X117.5 Y117.5 toward X20 Y20). Note the refusal message. Then G0 to the stop position it reports, check with a paper slip that the nozzle is clear of the bed. Home X and Y (G28 X Y) and note the homing report's correction for X and Y. Repeat three times. Restore the knob.
Expected: refused with 'travel stopped by the eddy travel guard', 'within 1.14 mm', the stop before the corner, the bed height named about 1.36 mm higher than at the homing point, the reading at the stop about 1.14 mm or less, 'Z lifted to' about 4.85; no 'no longer homed' (stop at 50 mm/s); the nozzle clear of the bed at the stop; the X/Y homing corrections afterwards within one microstep (0.0125 mm at 16 microsteps on the Ender's 40 mm rotation distance; VERIFY the steps per mm); the machine stays Ready. Record the stop latency (in the message: "(N ms after the trigger)") and compare with the simulator's 3.7 ms.

Part B, the nozzle-leading side (added in the review of ksk-3mdo, finding 1; changed by slice 2, ksk-hmok, and its review: docs/eddy-travel-guard-proposal.md 'The slope rule and coverage'). Toward +X the nozzle leads the coil by 40 mm. With the default guard-slope 2.5 % the guard height of every X/Y move is 2.5 % x (41.23 + 50 x 0.011) + 0.1 = 1.145 mm (the same in every direction: a slope toward the nozzle's side of the coil matters whichever way the head moves): it covers a slope up to 2.5 % in any direction, and with the bed tilted BEFORE Z homing toward +X it fires from 1.75 % (the nozzle can meet the bed only from 2.13 %). Implementation: ksk-3mdo and ksk-hmok.
B1 (the stop with the nozzle leading, bed moved after homing). G28. Measure the bed slope along X: probe-at 60 127.5 and probe-at 200 127.5, note both z. Then WITHOUT releasing the motors (no M84: Z stays homed), turn both right-hand knobs by the same amount so the right side rises about 2.5 mm (about 1.5 % across the knobs; NOT more than 2 %). Do: kiseki-cli probe-at 230 127.5 (the coil travels from X117.5 toward X190). Then G0 to the reported stop X/Y at the travel Z (2.5) and measure the nozzle clearance with feeler gauges.
Expected B1: refused with 'travel stopped by the eddy travel guard', 'within 1.14 mm', the bed named about 1.36 mm higher than at the homing point; X/Y stay homed (50 mm/s); nozzle clearance at the stop about 1.145 - s x 40.2 (0.54 mm at 1.5 %), within 0.1 mm. Record s (from the knob turn, or from two probe-at after re-homing Z at the end).
B2 (bed tilted before homing, slice 1's known limit now covered). Turn the right-hand knobs further so the right side is about 2.2 % up across the bed (5 mm over 235 mm; check with probe-at after the next G28: z at X200 about 0.022 x 42.5 = 0.9). G28 (Z homed again: the bed is at Z 0 under the coil's homing point). Do: kiseki-cli probe-at 235 127.5.
Expected B2: a guard stop ('within 1.14 mm', about 1.36 mm higher than at the homing point) with the nozzle clear of the bed at the stop (simulator: 0.26 mm at 2.2 %; check with a paper slip at the reported stop X/Y at Z 2.5). If no stop comes, abort the test there (stop the probe-at with kiseki-cli halt): the nozzle may touch. Do not repeat above 2.5 %. Restore the knobs.
