---
# blt-esok
title: Change TMC2209 run/hold current on an enabled motor at standstill
status: todo
type: feature
priority: low
created_at: 2026-11-27T01:13:10Z
updated_at: 2026-11-27T01:13:10Z
parent: blt-ekw6
---

Protocol 8 refuses every driver register write while a motor is enabled (decided 2026-11-27), so changing current (e.g. a higher run current for a Z move, lower hold current while idle) needs a release, which drops an unbraked Z axis. Possible design: a device-side safe subset (IHOLD_IRUN only, only at standstill with no stream queued, after the write the motor stays configured) with its own check. Not built.

## Note (ksk-k5sd, 2026-12-06)

The device side is built by ksk-k5sd (user decision 2026-12-06): writes to
the retune registers (IHOLD_IRUN, CHOPCONF, GCONF, ...) are accepted on an
enabled motor at standstill and keep it configured, still refused while it
moves; the host has kiseki_host::tmc2209::retune / retune_motor, used by
sensorless homing. What stays open here is a user-facing current change
outside homing (a G-code or API to set run/hold current), not built.
