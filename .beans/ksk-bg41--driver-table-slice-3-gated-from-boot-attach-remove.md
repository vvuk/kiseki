---
# ksk-bg41
title: 'Driver table slice 3: gated from boot, attach removed'
status: todo
type: task
priority: normal
created_at: 2026-12-09T04:40:46Z
updated_at: 2026-12-09T05:13:31Z
parent: ksk-upb1
blocked_by:
    - ksk-0dnm
---

docs/driver-table-proposal.md sections 3, 5, 6, 7 and slice 3. Safety-critical (when a motor is gated): strongest model, delta review after the fix round.

- [ ] firmware hal driver() from DRIVER; simulator SimResources per-motor drivers from board + socket-modules (kiseki-machine sim.rs passes the config's)
- [ ] fw-core: LMotor::attached, StepOutput::comm_line/comm_spi, DriverJob::socket, driver_attach removed; gated = table entry and not configured
- [ ] kiseki-proto: kiseki/driver/attach (0x16, not reassigned), DriverAttach, DriverError::BoardDriver/BadAddress, SocketBusy variants removed; SCHEMA_HASH changes, PROTOCOL_VERSION unchanged
- [ ] kiseki-host attach_driver, kiseki-machine bring-up attach branch, kiseki-device driver attach removed; messages point at cargo build-fw
- [ ] tests: fw-core tests_driver (gated from boot, host loss keeps flags); e2e octopus.rs, tmc5160.rs, Sovol: enable before setup refused NotConfigured on a socket motor and the Sovol Z line, absent module fails bring-up and stays gated, plain-declared fitted module never addressed
- [ ] docs: protocol.md, tmc2209.md, config.md, board-definition.md, dev/03, dev/06, user/10
- [ ] scrap ksk-2g0h (moot)
Covers ksk-pukh (scrapped 2026-12-08).


Note from slice 1 (ksk-2056): derive now leaves every motor no stepper uses unused (unused-motors), but the simulator (kiseki-machine sim.rs) still marks only SimOptions::unused_motors unavailable; build SimResources' table and unavailable mask from the same derived options here.

Note from slice 2 (ksk-0dnm): the simulator (kiseki-sim `SimResources::comm_lines`/`comm_spi`) still accepts the pre-slice-2 attach set (any socket with a comm pin or spi-bus, any chip), while the firmware now accepts an attach only for a comm pin with a table entry, a TMC5160 only on an `Spi` entry. The simulator must follow the firmware's attach/route rules (the same table), not its own.
