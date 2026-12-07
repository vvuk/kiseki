---
# ksk-yo7z
title: 'hwtest 295: eddy travel guard relay latency over CAN with the coil on a toolhead board (ksk-3mdo)'
status: todo
type: task
created_at: 2026-12-07T04:42:48Z
updated_at: 2026-12-07T04:42:48Z
parent: ksk-jnvq
blocked_by:
    - ksk-3mdo
    - ksk-oxkf
---

Closes: the relayed guard stop over CAN (coil on a CAN toolhead board, X/Y motors on the mainboard: the Trident eddy fixture's layout, configs/sim/trident-eddy.kdl), whose latency the design took as 11 ms (unmeasured; simulator 3.7 ms). Needs a printer with an eddy coil on a CAN toolhead board (not on the bench as of 2026-12-06).
Implementation: ksk-3mdo
Equipment: a CoreXY with the X/Y motors on the mainboard and an eddy coil on the CAN toolhead board, calibrated, probing speed 200 mm/s.
Setup: X Y Z homed; one bed corner raised by hand about 2.5 mm (motors released), G28.
Do: probe-at a point beyond the raised corner, five times (home X Y after each: the stop at 200 mm/s unhomes them). Record the message, the stop latency (in the message: "(N ms after the trigger)") and the stop path (trigger to stop X/Y, from the message).
Expected: the stop before the corner every time; latency under 11 ms (stop path under 2.2 mm at 200 mm/s); X/Y no longer homed, the machine Ready, Z lifted; after G28 X Y, nothing else needed.
