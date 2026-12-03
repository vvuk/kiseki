---
# ksk-i5di
title: Eddy probe bus clock and pull-ups at run time from kiseki/eddy-probe/cfg bus_mode
status: completed
type: task
priority: normal
created_at: 2026-12-02T22:12:44Z
updated_at: 2026-12-02T12:00:00Z
---

Firmware applies EddyProbeConfig::bus_mode (already on the wire) when it builds the I2C driver per configure (STM32 Port::open, RP2040 likewise); poll period and transfer timeout from kiseki_proto::eddy_probe_timing at run time, instead of refusing a mismatch with the compiled mode. Remove KISEKI_EDDY_PROBE_KHZ / KISEKI_EDDY_PROBE_PULLUPS and their build-hash terms. Pins stay compile time. EBB36 flash size ignored for now (user 2026-12-02). After ksk-g6xe.
- [x] firmware + tests
- [x] remove build options, docs, decisions row

## Scope widened 2026-12-02 (user): one round with ksk-ekpa and bus settings on the bus

- [x] Bus clock and pull-ups are run-time: removed from build options, KISEKI_* variables, build hash (fixes ksk-ekpa)
- [x] RP2040 and STM32 power-on defaults before configuration: 400 kHz, external pull-ups
- [x] Settings move from `eddy-probe` to the bus: board `i2c-bus "LDC" { i2c ...; speed-khz 400; internal-pull-ups #false }`; printer config defines a bus on header pins `i2c-bus "probe" scl="main:EXP1.8" sda="main:EXP1.6" { speed-khz 100; internal-pull-ups #true }` used by `eddy-probe "eddy" bus="probe"`, and overrides a board bus with `i2c-bus "x" from="eddy:LDC" { speed-khz 100 }` (syntax PROPOSED, child names to confirm); `i2c-khz`/`i2c-internal-pull-ups` leave the eddy-probe node (board and printer)
- [x] All configs, docs, decisions rows, hardware-test queue migrated

## Summary of changes (2026-12-02)
- Firmware applies bus_mode at run time (shared ldc1612_task mode switch; STM32 i2c_bus.rs, RP2040 ldc1612.rs); power-on 400 kHz, pull-ups off; undefined mode bits refused Bus.
- KISEKI_EDDY_PROBE_KHZ/_PULLUPS removed (refused if set), out of build options and the hash; one image per wiring (fixes ksk-ekpa).
- Bus settings on the bus: board i2c-bus speed-khz/internal-pull-ups; printer i2c-bus on pins or from= a board bus (child-by-child override); eddy-probe bus=; old sensor=/scl=/sda=/i2c-khz/i2c-internal-pull-ups refused with the new form (PROPOSED).
- Configs, sim, tests, docs, decisions, hardware tests 246 (new), 91/190/234/245 updated. SCHEMA_HASH unchanged.
- Deferred: ksk-k1u0 (EBB36 probe image 60 B over the Katapult region).

## Summary of Changes

Eddy probe bus clock and pull-ups applied at run time from EddyProbeConfig::bus_mode (STM32, RP2040, shared task re-opens on a mode change); KISEKI_EDDY_PROBE_KHZ/PULLUPS removed from build options and hash (closes ksk-ekpa); defaults 400 kHz external on every chip; settings on `i2c-bus` (board, printer, from= override), probe names it with bus=; configs, docs, tests migrated. Reviewed, one fix round, landed 2026-12-02. EBB36 probe image 60 B over budget: ksk-k1u0.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 091 (ksk-mvdz, todo)
- hwtest 092 (ksk-gnmt, todo)
- hwtest 093 (ksk-qu1c, todo)
- hwtest 094 (ksk-poe0, todo)
- hwtest 095 (ksk-kkee, todo)
- hwtest 096 (ksk-p9zv, completed)
- hwtest 097 (ksk-7a2b, todo)
- hwtest 099 (ksk-0pno, todo)
- hwtest 100 (ksk-t3es, todo)
- hwtest 101 (ksk-3o98, todo)
- hwtest 102 (ksk-7tiz, todo)
- hwtest 103 (ksk-v30n, todo)
- hwtest 105 (ksk-f53i, todo)
- hwtest 192 (ksk-hcwm, todo)
- hwtest 193 (ksk-cwj1, completed)
- hwtest 195 (ksk-09w7, todo)
- hwtest 246 (ksk-xpca, todo)
