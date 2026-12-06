---
# ksk-stgy
title: 'hwtest 277: Idle hotend next to a 110 °C bed: passive warming rate and no stuck-on fault (Ender 3)'
status: todo
type: task
created_at: 2026-12-06T17:41:13Z
updated_at: 2026-12-06T19:00:00Z
parent: ksk-4z4l
---

Closes: the hardware claim of ksk-mxbp (the stuck-on rules: rate, above target, passive ceiling 75 °C; an idle heater warmed from outside is no fault, docs/thermal.md "Stuck on").

Equipment: the Ender 3 (SKR Mini E3 V3.0), configs/printers/ender3-skr-mini-eddy.kdl, bed max-temp allows 110 °C (otherwise use the highest allowed bed target and say so).

Setup: daemon running (terminal 1 kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl), printer cold (hotend and bed at room temperature), part fan off, homed (G28), nozzle parked high (at least 30 mm) over the bed centre. Common setup: docs/hardware-test-queue.md.

Do:
1. kiseki-cli console: M140 S110 (hotend stays off, no M104).
2. Every 30 s for 25 min record the hotend and bed temperatures (kiseki-cli temps). This is the soak with the nozzle parked high.
3. Step case (as G28, soak, then an eddy mesh): with the bed still at 110 °C, lower the nozzle to the probing height (2 to 3 mm over the bed, as the eddy mesh probes). From the moment it arrives, record the hotend temperature every 2 s (or faster) for 5 min, then every 30 s for 10 min more.

Expected:
- No machine fault; in particular no 'heater stuck on' for the hotend.
- Soak: record the peak hotend rate in °C/min and the end temperature.
- Step: record the fastest hotend rise over any 20 s window (the hotend stuck-grace; from the 2 s samples) and the end temperature. The rate rule faults at a rise of 10 °C (stuck-rise) in 20 s; the review estimates a step of 55 to 139 °C above the block is needed for that, depending on the hotend's own time constant (docs/thermal.md "Stuck on"). If the fastest 20 s rise exceeds 3 °C, open a bug bean.
- The hotend's highest temperature in either case stays under the passive ceiling of 75 °C with margin; record it. If it comes within 10 °C of 75 °C, open a bug bean (the default ceiling would then be too low for this printer).

Implementation: ksk-mxbp
