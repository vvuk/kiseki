---
# ksk-7gi8
title: 'hwtest 260: TURN_OFF_HEATERS removes power from every heater on the Ender 3 (ksk-enc8)'
status: todo
type: task
created_at: 2026-12-04T23:26:12Z
updated_at: 2026-12-04T23:26:12Z
parent: ksk-4z4l
blocked_by:
    - ksk-9ars
---

Closes: TURN_OFF_HEATERS sends zero duty to every heater and an earlier queued target cannot reheat (simulator only so far).

Equipment: the Ender 3, a multimeter or clamp meter on the hotend and bed heater outputs (hwtest 052 setup), a hand on the power switch.

Setup: daemon on configs/printers/ender3-skr-mini-eddy.kdl, enabled, homed.

Do:
1. Hotend 150 °C and bed 50 °C (M104/M140), wait until both outputs switch.
2. `kiseki-cli gcode TURN_OFF_HEATERS`: measure both outputs; note the time until each reads 0 V.
3. A file job: `M140 S50`, a long G1 move (several seconds), `TURN_OFF_HEATERS` placed so that it is read while the M140's print time is still ahead (read-ahead), then a dwell. The bed must stay unpowered when the move's print time passes the M140.
4. During a printing job, inject `TURN_OFF_HEATERS` from the console: refused with the extrusion-minimum text, heaters unchanged; pause the job, inject it again: every output at 0 V.

Expected: every heater output at 0 V within about 0.5 s of the command (one report period); no reheat from the earlier M140; fans unchanged; the machine stays ready (not an emergency stop).

Implementation: ksk-sm2s, ksk-3wzc, ksk-ivoo
