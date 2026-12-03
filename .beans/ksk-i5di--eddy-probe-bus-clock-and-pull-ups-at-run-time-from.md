---
# ksk-i5di
title: Eddy probe bus clock and pull-ups at run time from kiseki/eddy-probe/cfg bus_mode
status: in-progress
type: task
priority: normal
created_at: 2026-12-02T22:12:44Z
updated_at: 2026-12-03T00:58:57Z
---

Firmware applies EddyProbeConfig::bus_mode (already on the wire) when it builds the I2C driver per configure (STM32 Port::open, RP2040 likewise); poll period and transfer timeout from kiseki_proto::eddy_probe_timing at run time, instead of refusing a mismatch with the compiled mode. Remove KISEKI_EDDY_PROBE_KHZ / KISEKI_EDDY_PROBE_PULLUPS and their build-hash terms. Pins stay compile time. EBB36 flash size ignored for now (user 2026-12-02). After ksk-g6xe.
- [ ] firmware + tests
- [ ] remove build options, docs, decisions row

## Scope widened 2026-12-02 (user): one round with ksk-ekpa and bus settings on the bus

- [ ] Bus clock and pull-ups are run-time: removed from build options, KISEKI_* variables, build hash (fixes ksk-ekpa)
- [ ] RP2040 and STM32 power-on defaults before configuration: 400 kHz, external pull-ups
- [ ] Settings move from `eddy-probe` to the bus: board `i2c-bus "LDC" { i2c ...; speed-khz 400; internal-pull-ups #false }`; printer config defines a bus on header pins `i2c-bus "probe" scl="main:EXP1.8" sda="main:EXP1.6" { speed-khz 100; internal-pull-ups #true }` used by `eddy-probe "eddy" bus="probe"`, and overrides a board bus with `i2c-bus "x" from="eddy:LDC" { speed-khz 100 }` (syntax PROPOSED, child names to confirm); `i2c-khz`/`i2c-internal-pull-ups` leave the eddy-probe node (board and printer)
- [ ] All configs, docs, decisions rows, hardware-test queue migrated
