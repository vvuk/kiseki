---
# ksk-b255
title: Eddy probe on a CAN toolhead (EBB36)
status: todo
type: feature
created_at: 2026-11-28T01:53:35Z
updated_at: 2026-11-28T01:53:35Z
parent: ksk-ppoi
---

Deferred from ksk-g84e. The EBB36 V1.2 board file has a 4-pin I2C header (PB3 SCL / PB4 SDA) but no i2c-bus node, so its builds have no probe. Add an i2c-bus to the board file after checking the G0B1 alternate functions for PB3/PB4, then the probe trigger runs on the toolhead and the stop is relayed to the mainboard Z motors (keepalive path); overshoot budget then includes the relay latency (docs/triggered-stops.md).
