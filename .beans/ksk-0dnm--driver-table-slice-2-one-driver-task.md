---
# ksk-0dnm
title: 'Driver table slice 2: one driver task'
status: todo
type: task
created_at: 2026-12-09T04:40:45Z
updated_at: 2026-12-09T04:40:45Z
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
