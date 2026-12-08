---
# ksk-4oze
title: Soldered SPI drivers beside a UART driver bus or socket lines in one image
status: todo
type: task
created_at: 2026-12-08T20:09:15Z
updated_at: 2026-12-08T20:09:15Z
---

The firmware build refuses a board with soldered SPI drivers (driver "tmc5160" { spi-bus cs= }) and also a UART driver bus or socket lines (one driver task). A board like the Sovol Zero main board may have X/Y TMC5160 on SPI and other drivers on UART: dispatch SPI jobs from driver_bus::run as socket_bus::run does (docs/tmc5160.md 'Device side'). From ksk-fu66.
