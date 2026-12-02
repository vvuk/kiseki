---
# ksk-i5di
title: Eddy probe bus clock and pull-ups at run time from kiseki/eddy-probe/cfg bus_mode
status: todo
type: task
created_at: 2026-12-02T22:12:44Z
updated_at: 2026-12-02T22:12:44Z
blocked_by:
    - ksk-g6xe
---

Firmware applies EddyProbeConfig::bus_mode (already on the wire) when it builds the I2C driver per configure (STM32 Port::open, RP2040 likewise); poll period and transfer timeout from kiseki_proto::eddy_probe_timing at run time, instead of refusing a mismatch with the compiled mode. Remove KISEKI_EDDY_PROBE_KHZ / KISEKI_EDDY_PROBE_PULLUPS and their build-hash terms. Pins stay compile time. EBB36 flash size ignored for now (user 2026-12-02). After ksk-g6xe.
- [ ] firmware + tests
- [ ] remove build options, docs, decisions row
