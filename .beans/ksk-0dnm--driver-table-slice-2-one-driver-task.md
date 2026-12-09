---
# ksk-0dnm
title: 'Driver table slice 2: one driver task'
status: todo
type: task
priority: normal
created_at: 2026-12-09T04:40:45Z
updated_at: 2026-12-09T05:13:31Z
parent: ksk-upb1
blocked_by:
    - ksk-2056
---

docs/driver-table-proposal.md section 4 and slice 2.

- [ ] fw-stm32 drivers.rs: one task owning the UART driver bus (G0), the lines (H7: TIM6, TIM7, DMA2 ch0/1, Flex pins) and the declared SPI bus with its chip selects; dispatch by the generated DRIVER_ROUTE
- [ ] driver_bus / socket_bus / driver_spi keep only their transactions; their run loops go; main.rs builds one Transports
- [ ] cfgs drivers, driver_uart, driver_lines, driver_spi, driver_spi_hw; the two one-driver-task refusals in build.rs lifted (retires ksk-4oze)
- [ ] module-less comm pins input with pull-up from boot; a socket SPI module's chip select push-pull high from boot (decision 4)
- [ ] attach still exists: a job runs if the table routes the motor, else NoBus
- [ ] firmware check block, plus direct-build lines with KISEKI_SOCKET_MODULES for the Octopus and Manta; fw-support tests
- [ ] docs: fw/README, tmc5160.md Device side, dev/05-06
Overlap: ksk-nadl (driver_spi.rs, spi_open.rs, build.rs).


Note from slice 1 (ksk-2056): the pin macros driver_lines!/driver_cs! were not rendered in slice 1 (nothing expanded them); add them here with drivers.rs. Old DRIVER_ADDRESS/DRIVER_SPI/SOCKET_SPI/SOCKET_LINE* and Motor fields remain beside Motor::driver until this slice.

Note from the slice 1 review (note 8): the AGENTS.md Manta MOT-SPI build and clippy lines now always pass KISEKI_SOCKET_MODULES=M1=tmc2209,M2=tmc5160. Once this slice compiles cfgs from the table, "bus declared, no SPI module" is a different cfg set: keep or re-add a MOT-SPI line without modules (or confirm the SPI3 line covers it).
