---
# ksk-7j8t
title: 'Eddy probe: bit-banged I2C master and INTB data-ready'
status: todo
type: feature
created_at: 2026-11-28T02:09:35Z
updated_at: 2026-11-28T02:09:35Z
---

Deferred from the STM32 probe driver (ksk-g84e). (1) A thread-mode bit-banged I2C master on two raw pins, for a board whose reachable header pins have no hardware I2C function (not needed on the SKR Mini E3 V3.0: EXP1.4/5 = PB8/PB9 are I2C1 AF6; nor on the EBB36: PB3/PB4 = I2C2/I2C3). Logic would go in kiseki-fw-support next to ldc1612::recover. (2) INTB as a data-ready input (EXTI) instead of 1 ms STATUS polls: up to ~1 ms less latency and fewer bus transactions. (3) [done] The config/build bus check: `ProbeConfig.bus` is on the wire and the firmware answers `ProbeError::Bus` on a mismatch with its build-time bus (`ldc1612::check_bus`); the reply carries no pins, so the host says to rebuild with `KISEKI_EDDY_PROBE=<the config's pins>`.
