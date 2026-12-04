---
# ksk-ypbb
title: 'hwtest 261: An aborted TEMPERATURE_WAIT turns every heater off on the Ender 3 (ksk-enc8)'
status: todo
type: task
created_at: 2026-12-04T23:26:12Z
updated_at: 2026-12-04T23:26:12Z
parent: ksk-4z4l
blocked_by:
    - ksk-9ars
---

Closes: machine.abort during a console range wait ends it with every heater off, and a job's wait ends on cancel (simulator only so far).

Equipment: the Ender 3, a multimeter on the hotend output, a hand on the power switch.

Setup: daemon on configs/printers/ender3-skr-mini-eddy.kdl, enabled.

Do:
1. `SET_HEATER_TEMPERATURE HEATER=hotend TARGET=120`, then `TEMPERATURE_WAIT HEATER=hotend MINIMUM=200` from `kiseki-cli console`; after the output switches, Ctrl-C (machine.abort).
2. Note the answer (`wait for heater `hotend` aborted; every heater turned off`) and the time until the output reads 0 V.
3. `TEMPERATURE_WAIT HEATER=hotend MAXIMUM=300` right after: returns at once.
4. A file job with `M104 S120` then `TEMPERATURE_WAIT HEATER=hotend MINIMUM=200`: `kiseki-cli cancel` during the wait; job cancelled, output 0 V.

Expected: output at 0 V within about 1 s of the abort or cancel; no machine fault; the console answers the next line.

Implementation: ksk-sm2s, ksk-3wzc, ksk-ivoo
