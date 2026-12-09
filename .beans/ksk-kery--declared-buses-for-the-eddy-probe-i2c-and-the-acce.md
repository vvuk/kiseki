---
# ksk-kery
title: Declared buses for the eddy probe (I2C) and the accelerometer (SPI); build-fw refuses invalid configs
status: in-progress
type: feature
priority: normal
created_at: 2026-12-08T22:11:17Z
updated_at: 2026-12-08T22:34:01Z
---

Follow-up to ksk-fu66/ksk-4jik and the user decision of 2026-12-08 in docs/decisions.md (bus opened only when the printer config declares it).

- i2c-bus gets its own build option (KISEKI_I2C_BUS or similar), derived from the printer i2c-bus declaration only, same rule as spi-bus. The eddy-probe option no longer carries bus pins; cargo build-fw never reads bus details out of an eddy-probe or accelerometer node.
- eddy-probe always names a declared i2c-bus with bus=; naming board pins or a board bus directly on the probe is a config error naming the i2c-bus to declare (user, 2026-12-08). The i2c-bus itself keeps from= and scl=/sda=.
- accelerometer on SPI (EBB36 ADXL345 on SPI2) names a declared spi-bus; today it opens SPI2 with no declaration and a printer spi-bus on the EBB36 is refused because the board has no SPI drivers. Allow spi-bus on any board SPI bus.
- An unused declared i2c-bus is built in, as an unused spi-bus is.
- cargo build-fw refuses a config the host would refuse (today a TMC5160 with no declared bus is a load error in kiseki-printer check but build-fw still builds a bus-less image).
- Move every repo and test config over; docs config.md, eddy-probe.md, resonance-measurement-proposal.md, fw/README.md, AGENTS.md check lines.

## Todo
- [ ] i2c-bus build option from the declaration
- [ ] eddy-probe names a declared bus only
- [ ] accelerometer names a declared spi-bus
- [ ] build-fw refuses invalid configs
- [ ] configs, tests, docs
