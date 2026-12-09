---
# ksk-lcxp
title: One SPI bus shared by SPI stepper drivers and an accelerometer on one device
status: todo
type: feature
created_at: 2026-12-09T01:01:18Z
updated_at: 2026-12-09T01:01:18Z
---

Since ksk-kery a device opens one SPI bus, the one its printer config declares: the board's driver SPI bus (TMC5160 drivers, socket modules; blocking hardware SPI or bit-banged, driver task) or the bus its accelerometer is on (ADXL345; async hardware SPI with DMA1 CH4/CH5, accelerometer task). A board with both on ONE bus, or a device that needs both buses at once, is refused by the config loader and the build (spi_bus::resolve, accelerometer::resolve_sensors, tables::spi_bus_accelerometer). No repo board needs it yet (EBB36: ADXL345 on SPI2, no SPI drivers; Manta/Octopus: drivers, no accelerometer). Building it needs: either one SPI peripheral shared by both tasks behind an async mutex with per-device mode/clock reconfiguration and chip-select discipline, or two buses per image (the spi-bus option a list, one declaration per bus). Decide which when a board needs it.
