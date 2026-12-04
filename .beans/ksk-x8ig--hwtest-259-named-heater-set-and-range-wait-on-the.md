---
# ksk-x8ig
title: 'hwtest 259: Named heater set and range wait on the Ender 3 hotend and bed (ksk-enc8)'
status: todo
type: task
created_at: 2026-12-04T23:26:12Z
updated_at: 2026-12-04T23:26:12Z
parent: ksk-4z4l
blocked_by:
    - ksk-9ars
---

Closes: SET_HEATER_TEMPERATURE and TEMPERATURE_WAIT on real heaters (simulator only so far).

Equipment: the Ender 3 (SKR Mini E3 V3.0), the daemon on its host, a hand on the power switch (hwtest 055 setup).

Setup: daemon running on configs/printers/ender3-skr-mini-eddy.kdl, machine enabled, hotend and bed cold.

Do:
1. `kiseki-cli gcode 'SET_HEATER_TEMPERATURE HEATER=hotend TARGET=150'`, then `TEMPERATURE_WAIT HEATER=hotend MINIMUM=145 MAXIMUM=155`; note the time it takes and the reading at return.
2. The same for the bed: TARGET=50, `TEMPERATURE_WAIT HEATER=bed MINIMUM=48`.
3. `SET_HEATER_TEMPERATURE HEATER=bed TARGET=0`, then `TEMPERATURE_WAIT HEATER=bed MAXIMUM=40`: returns once the bed has cooled; its target stays 0 throughout.
4. Errors: `TEMPERATURE_WAIT SENSOR=hotend` names the sensor list; `SET_HEATER_TEMPERATURE HEATER=hotend TARGET=300` is refused, target unchanged.
5. A file job with the same lines plus a G1 before the wait: the status line reads `waiting for heater hotend` while it waits; `kiseki-cli tui` and the web monitor show the same text.

Expected: each wait returns only with the reading inside the range, no output on success, no target set by a wait; refusals change nothing.

Implementation: ksk-sm2s, ksk-3wzc, ksk-ivoo
