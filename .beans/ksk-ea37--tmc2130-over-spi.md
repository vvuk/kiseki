---
# ksk-ea37
title: TMC2130 over SPI
status: todo
type: task
created_at: 2026-12-08T20:09:15Z
updated_at: 2026-12-08T20:09:15Z
---

Deferred from ksk-fu66: the TMC2130 on the SPI driver bus (same 40-bit datagram, VERSION 0x11, current via CHOPCONF.vsense and IRUN, no GLOBALSCALER). Needs its datasheet in ~/proj/kiseki-docs and a host module like tmc5160.rs; the wire kind (DriverKind) is a schema change.
