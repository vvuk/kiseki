---
# ksk-0dnm
title: 'Driver table slice 2: one driver task'
status: completed
type: task
priority: normal
created_at: 2026-12-09T04:40:45Z
updated_at: 2026-12-09T06:46:12Z
parent: ksk-upb1
blocked_by:
    - ksk-2056
---

docs/driver-table-proposal.md section 4 and slice 2.

- [x] fw-stm32 drivers.rs: one task owning the UART driver bus (G0), the lines (H7: TIM6, TIM7, DMA2 ch0/1, Flex pins) and the declared SPI bus with its chip selects; dispatch by the generated DRIVER_ROUTE
- [x] driver_bus / socket_bus / driver_spi keep only their transactions; their run loops go; main.rs builds one Transports
- [x] cfgs drivers, driver_uart, driver_lines, driver_spi, driver_spi_hw; the two one-driver-task refusals in build.rs lifted (retires ksk-4oze)
- [x] module-less comm pins input with pull-up from boot; a socket SPI module's chip select push-pull high from boot (decision 4)
- [x] attach still exists: a job runs if the table routes the motor, else NoBus
- [x] firmware test configs (g0-uart-spi normal; octopus-mixed-modules, manta-mot-spi full), plus direct-build lines with `socket-modules` for the Octopus and Manta; fw-support tests
- [x] docs: fw/README, tmc5160.md Device side, dev/05-06
Overlap: ksk-nadl (driver_spi.rs, spi_open.rs, build.rs).


Note from slice 1 (ksk-2056): the pin macros driver_lines!/driver_cs! were not rendered in slice 1 (nothing expanded them); add them here with drivers.rs. Old DRIVER_ADDRESS/DRIVER_SPI/SOCKET_SPI/SOCKET_LINE* and Motor fields remain beside Motor::driver until this slice.

Note from the slice 1 review (note 8): the Manta MOT-SPI test config now always passes `socket-modules "M1=tmc2209,M2=tmc5160."` Once this slice compiles cfgs from the table, "bus declared, no SPI module" is a different cfg set: keep or re-add a MOT-SPI line without modules (or confirm the SPI3 line covers it).



Hardware tests: hwtest 354 (ksk-h6by), hwtest 355 (ksk-uc8a); notes added to 122, 329, 330, 339, 341, 346.

## Summary of Changes

- `fw/kiseki-fw-stm32/src/drivers.rs`: the one driver task. `Transports` holds the UART driver bus (`Option`, `None` = config failed: `Bus`), the lines' `socket_bus::Hw` and per-motor lines, the declared SPI bus and per-motor chip selects, each under its cfg; the loop takes fw-core's job, dispatches with `kiseki_fw_support::driver_route::job_route(&DRIVER_ROUTE, motor, kind.spi())` (else `NoBus`), finishes it. `driver_bus::run`/`run_failed`, `socket_bus::run`/`idle_line`, `driver_spi::run`/`transact_socket`/`cs` removed; transactions unchanged.
- build.rs: cfgs `drivers`, `driver_uart` (was `driver_bus`), `driver_lines` (was `socket_bus`), `driver_spi`, `driver_spi_hw` from the table's routes (`driver_spi_board` gone); the two one-driver-task refusals removed (ksk-4oze); the USART interrupt bound only with a `Uart` entry.
- fw-support `tables`: `driver_table_render` also renders `DRIVER_ATTACH`, `DRIVER_PINS`, `driver_lines!`, `driver_cs!`, `parked_cs!`, `idle_comm_pins!`; `driver_spi_render` renders the bus only with an `Spi` entry; `spi_bus_open` asks the table; `DRIVER_ADDRESS`, `DRIVER_SPI`, `SOCKET_SPI`, `SOCKET_LINE*`, `socket_lines!`, `driver_spi_cs!`, `driver_spi_parked_cs!` removed. Tests: `driver_route::tests::dispatch`, `tables::tests::driver_table_pins`, SPI tests follow.
- main.rs: driver pins taken right after the power outputs are held (chip selects high, lines/module-less comm pins pull-up, parked chip selects high); one `drivers::run` future.
- hal.rs: `driver`/`comm_line`/`comm_spi` from `DRIVER`, `DRIVER_ATTACH`, `DRIVER_ROUTE` (attach accepted only on a comm pin with an entry).
- Fixture board `fw/test-configs/boards/stm32g0b1-uart-spi-check.board.kdl`; test configs: `g0-uart-spi` (normal: build, tick-code, clippy), full set `octopus-mixed-modules`, `manta-mot-spi` (note 8), `ebb36-unused-e` gains clippy.
- Docs: proposal "As built: slice 2", fw/README, tmc5160.md Device side, tmc2209.md Socket lines, board-definition.md, protocol.md attach errors, dev/05, dev/06, dev/11, dev/12-status, user guide 10, AGENTS.md index.
- hwtests 354 (ksk-h6by), 355 (ksk-uc8a); notes on 122, 329, 330, 339, 341, 346. Handoff: docs/handoff/ksk-0dnm.md.
