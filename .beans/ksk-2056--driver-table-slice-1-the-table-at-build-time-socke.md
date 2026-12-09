---
# ksk-2056
title: 'Driver table slice 1: the table at build time (socket-modules option)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-09T04:32:24Z
updated_at: 2026-12-09T04:46:54Z
parent: ksk-upb1
---

docs/driver-table-proposal.md section 2 and slice 1. Decided 2026-12-08: motors no stepper uses are inert (derived unused-motors, board mode adds none); board mode names modules with firmware { socket-modules "M0=tmc2209" ... } (board mode only).

- [ ] kiseki-board: OptionKey SocketModules (KISEKI_SOCKET_MODULES, "socket-modules"), value <motor>=<kind>[@<address>] in board motor order, parser shared with build.rs and the simulator; hash tests
- [ ] kiseki-config: FirmwareView reads the steppers' socket modules (motor, kind, address, origin) with the full loader's module checks; firmware_options::derive sets socket-modules; refused in a printer firmware node; derived unused-motors for motors no stepper names (union with the firmware node's)
- [ ] kiseki-fwbuild / kiseki-config: firmware { socket-modules } accepted in board mode only, checked like config modules
- [ ] fw-support tables: driver_table resolver (per-motor kind, address, Route Uart/Line/Spi), all refusals of section 2.3, rendered DRIVER / DRIVER_ROUTE and pin macros; tests incl. a G0 board with a UART bus and a soldered TMC5160
- [ ] fw-stm32 build.rs emits the constants (unused by firmware code yet)
- [ ] AGENTS.md cargo build-fw check lines (Trident main shows socket-modules); config and fwbuild tests; pinned hashes updated
- [ ] docs: config.md, fw/README build options, docs/dev/11
Overlap: ksk-nadl touches build.rs; land after it or rebase.
