---
# ksk-upb1
title: 'Driver table: every stepper driver known at build time, no attach'
status: todo
type: feature
priority: normal
created_at: 2026-12-09T04:32:10Z
updated_at: 2026-12-09T07:01:53Z
---

Design: docs/driver-table-proposal.md (design accepted 2026-12-08, the user's seven decisions recorded there; constraints in docs/decisions.md). A per-motor driver table generated at build time from the board file plus the printer config (socket-modules build option, in the build hash), one driver task per STM32 image owning every driver transport (UART bus, lines, declared SPI bus), every register-bus driver gated from boot, kiseki/driver/attach removed (SCHEMA_HASH changes, PROTOCOL_VERSION not bumped). Retires ksk-4oze, covers ksk-pukh, makes ksk-2g0h moot. Overlap: ksk-nadl (build.rs, spi_open.rs).

## Slices
- [x] 1. The table at build time (ksk-2056) (option, config derivation, board-mode node, fw-support resolver, build.rs constants; firmware does not use them yet)
- [x] 2. One driver task (ksk-0dnm) (drivers.rs, dispatch by DRIVER_ROUTE; lifts the one-driver-task refusals, ksk-4oze)
- [x] 2b. comm-pin-idle for module-less socket pins (ksk-d7w0)
- [ ] 3. Gated from boot, attach removed (ksk-bg41; fw-core, proto, sim, host, kiseki-device; safety-critical: delta review)
- [ ] 4. Docs sweep and hwtests (ksk-qu3g) (rewrite 122, 329, 330, 339, 340, 341, 149; new: socket motor and Sovol Z line refused before setup)

## Decisions (user, 2026-12-08)
All seven recorded in the proposal: unused motors inert; board-mode firmware { socket-modules }; module-less comm pins pull-up by default, comm-pin-idle to change; socket SPI CS push-pull high; ksk-pukh scrapped; SocketBusy removed in slice 3; slices land separately.
