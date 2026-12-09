---
# ksk-kery
title: Declared buses for the eddy probe (I2C) and the accelerometer (SPI); build-fw refuses invalid configs
status: completed
type: feature
priority: normal
created_at: 2026-12-08T22:11:17Z
updated_at: 2026-12-09T01:11:59Z
---

Follow-up to ksk-fu66/ksk-4jik and the user decision of 2026-12-08 in docs/decisions.md (bus opened only when the printer config declares it).

- i2c-bus gets its own build option (KISEKI_I2C_BUS or similar), derived from the printer i2c-bus declaration only, same rule as spi-bus. The eddy-probe option no longer carries bus pins; cargo build-fw never reads bus details out of an eddy-probe or accelerometer node.
- eddy-probe always names a declared i2c-bus with bus=; naming board pins or a board bus directly on the probe is a config error naming the i2c-bus to declare (user, 2026-12-08). The i2c-bus itself keeps from= and scl=/sda=.
- accelerometer on SPI (EBB36 ADXL345 on SPI2) names a declared spi-bus; today it opens SPI2 with no declaration and a printer spi-bus on the EBB36 is refused because the board has no SPI drivers. Allow spi-bus on any board SPI bus.
- An unused declared i2c-bus is built in, as an unused spi-bus is.
- cargo build-fw refuses a config the host would refuse (today a TMC5160 with no declared bus is a load error in kiseki-printer check but build-fw still builds a bus-less image).
- Move every repo and test config over; docs config.md, eddy-probe.md, resonance-measurement-proposal.md, fw/README.md, AGENTS.md check lines.

## Todo
- [x] i2c-bus build option from the declaration
- [x] eddy-probe names a declared bus only
- [x] accelerometer names a declared spi-bus
- [x] build-fw refuses invalid configs
- [x] configs, tests, docs


## Summary of Changes

User decision 2026-12-08 (docs/decisions.md) built for the I2C bus and the accelerometer:

- Build options: `i2c-bus` (`KISEKI_I2C_BUS`: board i2c-bus name or `<scl>,<sda>`; unset = no bus, the G0 "board's first i2c-bus" default is gone) replaces `eddy-probe` (`KISEKI_EDDY_PROBE`); the accelerometer is selected by `spi-bus` (`KISEKI_SPI_BUS` naming the bus a board accelerometer is on, EBB36 `SPI2`), `accelerometer` (`KISEKI_ACCELEROMETER`) removed. Both old names are in `REMOVED` (refused with the replacement). `i2c-bus off`/`spi-bus off` fold to unset in the hash.
- kiseki-config: `i2c-bus` public (`I2cBusConfig`, `option_value` `@scl,@sda` or board bus name), one per device, in `PrinterConfig::i2c_buses` and the firmware view. `eddy-probe` always names a declared `i2c-bus` with `bus=`; a board probe (`from=`) needs `bus=` too, naming the bus declared on its board bus (error names the two lines to write); `scl=`/`sda=`/`sensor=` on the probe stay refused. `accelerometer` takes required `bus=` naming a declared `spi-bus` on its board bus by `from=` (pin form refused: hardware SPI), not the drivers' bus. `spi-bus` allowed on the drivers' bus or an accelerometer's board bus; a bus carrying neither is refused naming the buses that do. One SPI bus per device; drivers + accelerometer on one bus refused (bean ksk-lcxp).
- derive: `i2c-bus` option from the declaration only (H7 refused, ksk-19g5; RP2040 board bus only); `spi-bus` refused on RP2040; accelerometer family check kept; no option read from eddy-probe/accelerometer nodes.
- cargo build-fw refuses what the host refuses for buses: the firmware view reads each stepper's `motor=` and `driver` child (nothing else) and runs the shared `spi_bus::check_stepper_bus` (factored out of the full load). check_stm32 runs the build script's bus functions. Board mode declares `i2c-bus "<board bus>"` for the generated board probe.
- Firmware: STM32 build.rs opens the I2C bus only with `KISEKI_I2C_BUS`; `tables::spi_bus_accelerometer` picks the accelerometer from the SPI option (then no driver SPI bus); RP2040 build.rs opens its I2C bus only with `KISEKI_I2C_BUS=<board bus>` and refuses `KISEKI_SPI_BUS`. Same code once a bus is open.
- Configs: ender3-skr-mini-eddy (`i2c-bus "ldc-i2c" from="eddy:LDC-I2C"`, probe `bus="ldc-i2c"`), configs/machines/deadender, configs/sim/corexy-accel-ebb36 (`spi-bus "accel"`), tests. AGENTS.md check lines moved to the new options (plus I2C-bus resolve lines, RP build/clippy with `KISEKI_I2C_BUS=LDC-I2C`).
- Hashes: board hashes unchanged; build hashes of every STM32G0 and RP2040 image changed (option text; pinned PIN_SKR 0x9a2f4701658a4b90, PIN_TOOL 0xa39116f63d695821); H7 images unchanged.
- Docs: config.md, eddy-probe.md, resonance proposal (as-built note), fw/README.md, board-definition.md, rp2040.md, user guide 03/04/06, dev 11 and 12-status, firmware-build-proposal table, decisions.md entry; Sovol Zero references pointed at ksk-6xhh (scrapped at the rebase: ksk-on50 declares the drivers). Open hwtest beans' setup lines updated to the new syntax.
- Beans: ksk-6xhh (Sovol Zero drivers, blocked by ksk-4oze), ksk-lcxp (shared SPI bus), hwtest 342 (ksk-p48z). Handoff: docs/handoff/ksk-kery.md.

Review round 2 (user decisions 2026-12-08), superseding the above where they differ:

- The ADXL345 task only with an `accelerometer` node: build option `accelerometer` (`KISEKI_ACCELEROMETER=<board resource>`, no longer removed), its bus still from the `spi-bus` declaration alone.
- Any board SPI bus may be declared by `from=`; one nothing drives is opened (`tables::spi_bus_open`, `src/spi_open.rs`). Pin form unchanged: the driver bus's wires only. H723 pin table gained SPI3.
