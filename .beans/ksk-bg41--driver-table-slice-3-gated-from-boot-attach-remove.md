---
# ksk-bg41
title: 'Driver table slice 3: gated from boot, attach removed'
status: completed
type: task
priority: normal
created_at: 2026-12-09T04:40:46Z
updated_at: 2026-12-09T17:29:24Z
parent: ksk-upb1
blocked_by:
    - ksk-0dnm
---

docs/driver-table-proposal.md sections 3, 5, 6, 7 and slice 3. Safety-critical (when a motor is gated): strongest model, delta review after the fix round.

- [x] firmware hal driver() from DRIVER; simulator SimResources per-motor drivers from board + socket-modules (kiseki-machine sim.rs passes the config's)
- [x] fw-core: LMotor::attached, StepOutput::comm_line/comm_spi, DriverJob::socket, driver_attach removed; gated = table entry and not configured
- [x] kiseki-proto: kiseki/driver/attach (0x16, not reassigned), DriverAttach, DriverError::BoardDriver/BadAddress, SocketBusy variants removed; SCHEMA_HASH changes, PROTOCOL_VERSION unchanged
- [x] kiseki-host attach_driver, kiseki-machine bring-up attach branch, kiseki-device driver attach removed; messages point at cargo build-fw
- [x] tests: fw-core tests_driver (gated from boot, host loss keeps flags); e2e octopus.rs, tmc5160.rs, Sovol: enable before setup refused NotConfigured on a socket motor and the Sovol Z line, absent module fails bring-up and stays gated, plain-declared fitted module never addressed
- [x] docs: protocol.md, tmc2209.md, config.md, board-definition.md, dev/03, dev/06, user/10
- [x] scrap ksk-2g0h (moot)
Covers ksk-pukh (scrapped 2026-12-08).


Note from slice 1 (ksk-2056): derive now leaves every motor no stepper uses unused (unused-motors), but the simulator (kiseki-machine sim.rs) still marks only SimOptions::unused_motors unavailable; build SimResources' table and unavailable mask from the same derived options here.

Note from slice 2 (ksk-0dnm): the simulator (kiseki-sim `SimResources::comm_lines`/`comm_spi`) still accepts the pre-slice-2 attach set (any socket with a comm pin or spi-bus, any chip), while the firmware now accepts an attach only for a comm pin with a table entry, a TMC5160 only on an `Spi` entry. The simulator must follow the firmware's attach/route rules (the same table), not its own.

Hardware tests: hwtest 357 (ksk-2mu5, Manta socket modules gated from boot, bigfoot), hwtest 358 (ksk-99tw, Sovol Zero Z line gated from boot). Not run on hardware.

## Summary of Changes

- fw-core: the gate comes from the build-time table alone (`StepOutput::driver`); attach state, `comm_line`/`comm_spi`, `DriverJob::socket` removed; every entry gated from boot, host loss keeps the flags.
- kiseki-proto: `kiseki/driver/attach` (0x16, retired), `DriverAttach`, `DriverError::{BoardDriver, BadAddress}`, the `SocketBusy` variants removed; SCHEMA_HASH 0x676b10889b7a5b78 -> 0xcc2634bfa22a7cb4, PROTOCOL_VERSION unchanged. Build hashes unchanged.
- firmware: `hal.rs` `driver()` reads `board::DRIVER` for every entry; `DRIVER_ATTACH` no longer rendered.
- host: `Client::attach_driver` and bring-up's attach branch removed; every driver set up alike; mismatches say to rebuild with `cargo build-fw`. kiseki-device `driver attach` answers with that error.
- simulator: `SimResources::motors` is the image's table (`SimDriver`), built from board + the config's socket-modules and unused-motors (`kiseki-machine` `image_drivers`); simulated chips separate; jobs routed by the firmware's `job_route`; motors no stepper uses now unavailable in the simulator too. Cross-checked against the build script's resolver on the repo's configs (`kiseki-fwbuild` `tests/sim_table.rs`) and against `derive` (`image_drivers_are_the_derived_build_options`).
- tests: fw-core gated from boot, failed write stays gated, host loss keeps flags; e2e Octopus socket modules gated before setup / after a failed setup / over host loss; Sovol Z line, Sovol TMC5160s and Octopus SPI/UART modules gated before setup. All fail with the gate removed (tried).
- docs: protocol.md, tmc2209.md, tmc5160.md, config.md, board-definition.md, dev/03, dev/06, dev/12-status, user/10, fw/README, decisions.md (status note), the proposal's "As built: slice 3"; handoff docs/handoff/ksk-bg41.md.
- ksk-2g0h scrapped (moot); attach-using hwtests noted for slice 4.

Fix round: every driver setup marks a motor the device reports configured unconfigured before its first register access (`MotorBus::for_setup`), so a failed re-setup after host loss leaves it gated (review finding 1; regression test in `kiseki-machine/tests/tmc5160.rs`). Clippy, hwtest 357 indices and stale attach docs fixed; the derived-options cross-check covers TMC5160 socket modules.
