---
# ksk-on50
title: Soldered TMC2209 on a dedicated single-wire line (Sovol Zero Z on PA6)
status: completed
type: feature
priority: normal
created_at: 2026-12-08T20:02:18Z
updated_at: 2026-12-09T01:20:32Z
---

The Sovol Zero main board's Z driver is a soldered TMC2209 on its own single-wire UART line PA6 (address 3, sense resistor 0.150 ohm, from the stock config); PA6 is not a USART pin. Kiseki's board format and host configure a TMC2209 on a dedicated line only for a socket (`driver "socket" { comm-pin }` plus the printer config's module), and a soldered `driver "tmc2209"` only on a `uart-bus`. The firmware's socket-line path (timer-paced DMA to the GPIO port, H7 only) would carry it; the H750's DMA1/DMA2 reach the GPIO ports (RM0433 Rev 9 Table 3, p. 104).

Needed: board vocabulary for a soldered TMC2209 with `comm-pin` (address and sense resistor as board facts), the host attaching and configuring it like a socket module, the board file `configs/boards/sovol-zero-main.board.kdl` updated (its Z stepper has no `driver` node now), hwtest beans. Found while building ksk-dobv.


## Summary of Changes

- Board vocabulary: `driver "tmc2209" { comm-pin "<pin>" address=<0..3>; sense-ohm ... }` (address required on a tmc2209's comm-pin, refused on a socket's, 0..3; `Driver::comm_address`, left out of the hash when absent). kiseki-board tests.
- Config: a soldered line TMC2209 becomes a DriverConfig with the board's address and sense resistor and `socket = Some(<stepper>)` (attach over the line); the comm pin is claimed; a printer-config module line on it is refused (as for any soldered driver). Config test on the real sovol-zero-main board.
- Machine: bring-up attaches it like a socket module (wording distinguishes soldered from module; socket hints only for modules).
- Simulator: a soldered line driver is a comm line with its chip at the board's address (`SimResources::line_addresses`).
- Firmware: tables treat a tmc2209 comm-pin as a SOCKET_LINE; socket lines on the H750 (same DMA2/DMAMUX1/TIM6/TIM7 path, RM0433 Rev 9 sec. 17.3.2 p. 696, Table 124 p. 697, Table 3 p. 104); soldered SPI drivers beside socket lines now build: socket_bus::run also runs the soldered SPI jobs (one driver task); driver_spi::run only without socket lines.
- configs/boards/sovol-zero-main.board.kdl: X/Y TMC5160 (cs PE0/PD4, 0.05 ohm) on spi-bus DRV-SPI (gpio PB4/PB5/PB6), Z TMC2209 on PA6 address 3, 0.150 ohm. configs/sim/sovol-zero-sim-main.board.kdl: Z on a line (address 3, 0.150 ohm).
- e2e: kiseki-machine tests/tmc5160.rs a_soldered_tmc2209_on_its_own_line_comes_up_configured.
- Docs: board-definition, tmc2209 'Socket lines', tmc5160, config, triggered-stops, dev/06, dev/12-status, fw/README (image list and H750 section; the normal Sovol image is now 134 868 B, above 128 KiB), AGENTS.md firmware block (Sovol image with DRV-SPI).
- Hardware tests: 339 (ksk-2bth, H750 line timing), 340 (ksk-ccvm, Z driver configured), 341 (ksk-5d5q, X/Y SPI beside the Z line). Deferred: ksk-pukh (gated from boot). Found: ksk-mzha (test flake).
