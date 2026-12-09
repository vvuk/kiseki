---
# ksk-p48z
title: 'hwtest 342: images built from declared buses still probe (deadender Eddy USB and SKR, after ksk-kery)'
status: todo
type: task
created_at: 2026-12-09T01:04:26Z
updated_at: 2026-12-09T01:04:26Z
parent: ksk-mchu
---

Closes: the claim that ksk-kery changed only which build option opens the I2C bus (now the config's `i2c-bus` declaration, `KISEKI_I2C_BUS`), not what the firmware does with it. Every STM32G0 and RP2040 build hash changed, so the bench machines need new images anyway.

Equipment: deadender (Ender 3, SKR Mini E3 V3.0 + BTT Eddy USB).

Setup: `cargo build-fw configs/machines/deadender.kdl --device eddy --flash` (options show `i2c-bus "LDC-I2C"`, hash 0x20a709de56ac6d9d at ksk-kery) and `--device main --flash` (no i2c-bus option; hash 0xe43f374c674f523b at ksk-kery).

Do: `kiseki-printer --config configs/machines/deadender.kdl`; connect; `home`; a few `eddy-probe` readings at 1, 2 and 5 mm.

Expected: both devices connect (no build-identity refusal); the probe answers and Z homes by the probe as before (hwtests of the eddy area); the eddy device log names the LDC-I2C bus at start-up. Also: an Eddy USB image built with no `i2c-bus` declaration (e.g. `cargo build-fw btt-eddy-usb --board --config-node 'remove "eddy-probe" "LDC"; remove "i2c-bus" "LDC-I2C"'`) enumerates, reports no eddy probe, and leaves GPIO20/21 untouched (optional, scope or multimeter: no pull-ups enabled, no clock).

Implementation: ksk-kery
