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
    - ksk-obj2
---

Closes: the eddy travel guard's stop on hardware (ksk-3mdo, docs/eddy-travel-guard-proposal.md 'As built: slice 1'): the relayed stop of the X/Y motors on the SKR by the coil on the Eddy USB.
Implementation: ksk-3mdo
Equipment: Ender 3, SKR Mini E3 V3.0, Eddy USB as the Z endstop (configs/printers/ender3-skr-mini-eddy.kdl), calibrated; feeler gauge or a sheet of paper.
Setup: the config as committed (probing speed 50, scan-height 2.5: guard height 0.75 mm with the probe-at depth 1). X Y Z homed. Then, with the motors released (M84) and nothing else changed, raise the bed at the front-left corner by turning its knob so that the bed there is about 2 mm higher than at the homing point (check with probe-at before turning: note z at nozzle X60 Y30), then G28 again.
Do: kiseki-cli probe-at 60 30 (the coil travels from X117.5 Y117.5 toward X20 Y20). Note the refusal message. Then G0 to the stop position it reports, check with a paper slip that the nozzle is clear of the bed. Home X and Y (G28 X Y) and note the homing report's correction for X and Y. Repeat three times. Restore the knob.
Expected: refused with 'travel stopped by the eddy travel guard', the stop before the corner, the bed height named about 1.75 mm higher than at the homing point, the reading at the stop about 0.75 mm or less, 'Z lifted to' about 5.25; no 'no longer homed' (stop at 50 mm/s); the nozzle clear of the bed at the stop; the X/Y homing corrections afterwards within one microstep (0.0125 mm at 16 microsteps on the Ender's 40 mm rotation distance; VERIFY the steps per mm); the machine stays Ready. Record the stop latency (in the message: "(N ms after the trigger)") and compare with the simulator's 3.7 ms.

Part B, the nozzle-leading side (added in the review of ksk-3mdo, finding 1; docs/eddy-travel-guard-proposal.md 'Coverage by direction'). Toward +X the nozzle leads the coil by 40 mm: the guard covers a planar slope only below (0.75 - 0.1) / (40 + 0.55) = 1.6 %, and with the bed tilted BEFORE Z homing it never fires there before contact (it needs 2.26 % to fire inside the X range).
B1 (the stop with the nozzle leading, bed moved after homing). G28. Measure the bed slope along X: probe-at 60 127.5 and probe-at 200 127.5, note both z. Then WITHOUT releasing the motors (no M84: Z stays homed), turn both right-hand knobs by the same amount so the right side rises about 2 mm (about 1.2 % across the knobs; NOT more than 1.5 %: above the covered slope the nozzle reaches the bed before the stop). Do: kiseki-cli probe-at 230 127.5 (the coil travels from X117.5 toward X190). Then G0 to the reported stop X/Y at the travel Z (2.5) and measure the nozzle clearance with feeler gauges.
Expected B1: refused with 'travel stopped by the eddy travel guard', the bed named about 1.75 mm higher than at the homing point; X/Y stay homed (50 mm/s); nozzle clearance at the stop about 0.75 - s x 40.2 (0.27 mm at 1.2 %), within 0.1 mm. Record s (from the knob turn, or from two probe-at after re-homing Z at the end).
B2 (the known limit, no contact expected at this slope). With the same knobs, G28 (Z homed again: the bed is at Z 0 under the coil's homing point). Do: kiseki-cli probe-at 230 127.5.
Expected B2: NO guard stop at 1.2 % (as documented: the guard cannot fire on this side below 2.26 %); the measurement returns a z of about s x 72.5 (0.87 mm at 1.2 %). This confirms the documented limit; do not repeat it at a slope above 2 % (the nozzle would meet the bed). Restore the knobs.
