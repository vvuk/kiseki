---
# ksk-2056
title: 'Driver table slice 1: the table at build time (socket-modules option)'
status: completed
type: task
priority: normal
created_at: 2026-12-09T04:32:24Z
updated_at: 2026-12-09T04:46:54Z
parent: ksk-upb1
---

docs/driver-table-proposal.md section 2 and slice 1. Decided 2026-12-08: motors no stepper uses are inert (derived unused-motors, board mode adds none); board mode names modules with firmware { socket-modules "M0=tmc2209" ... } (board mode only).

- [x] kiseki-board: OptionKey SocketModules (KISEKI_SOCKET_MODULES, "socket-modules"), value <motor>=<kind>[@<address>] in board motor order, parser shared with build.rs and the simulator; hash tests
- [x] kiseki-config: FirmwareView reads the steppers' socket modules (motor, kind, address, origin) with the full loader's module checks; firmware_options::derive sets socket-modules; refused in a printer firmware node; derived unused-motors for motors no stepper names (union with the firmware node's)
- [x] kiseki-fwbuild / kiseki-config: firmware { socket-modules } accepted in board mode only, checked like config modules
- [x] fw-support tables: driver_table resolver (per-motor kind, address, Route Uart/Line/Spi), all refusals of section 2.3, rendered DRIVER / DRIVER_ROUTE (pin macros moved to slices 2 and 2b: nothing expands them yet); tests incl. a G0 board with a UART bus and a soldered TMC5160
- [x] fw-stm32 build.rs emits the constants (unused by firmware code yet)
- [x] AGENTS.md cargo build-fw check lines (Trident main shows socket-modules); config and fwbuild tests; pinned hashes updated (no test pinned a changed hash; the Trident Manta's hash changed)
- [x] docs: config.md, fw/README build options, docs/dev/11
Overlap: ksk-nadl touches build.rs; land after it or rebase.

## Summary of Changes

Built on the simulator and the host; the firmware does not read the table yet (slice 2). Details: docs/driver-table-proposal.md "As built: slice 1".

- kiseki-board: `OptionKey::SocketModules` (`socket-modules`, `KISEKI_SOCKET_MODULES`, in the build hash) with `SocketModule`, `SocketModuleKind`, `parse_socket_modules`, `render_socket_modules` (refuses `plain`, unknown kinds, TMC2209 address > 3, any TMC5160 address, a motor twice); tests.
- kiseki-config: `FirmwareView` gains `socket_modules`, `motors_used`, `board_mode`; the firmware view reads each stepper's motor and module with the full load's rules (shared `socket_tmc`, `module_without_socket`; one motor used twice refused); `PrinterConfig::firmware_view` fills the same from the full load. `derive` sets `socket-modules` (board motor order) and `unused-motors` (firmware node's list joined with every motor 0..7 no stepper uses; none in board mode). `firmware { socket-modules }` parsed, refused outside board mode (naming the stepper `driver` line), checked against the board in board mode.
- kiseki-fwbuild: `check_stm32` parks the derived unused motors, selects the SPI bus as build.rs does and runs the resolver, so refusals name the option's source.
- fw-support: `driver_route::Route` (no_std, repr u8); `tables::driver_table` (per-motor `DriverEntry`: kind, address, route; every refusal of proposal 2.3, F1 SPI on a bit-banged bus allowed per ksk-nadl) and `driver_table_render`; tests for SKR, EBB36, Manta, Octopus, Sovol main, a G0 UART + soldered TMC5160 board, every refusal.
- fw-stm32 build.rs: resolves and emits `board::DRIVER`, `board::DRIVER_ROUTE` (dead code until slice 2).
- Tests moved: fwbuild's plain-SKR option text (now `unused-motors "X,Y,Z,E"`), the board-mode equivalence of the Trident's Manta (adds the firmware node), the identity test's second toolhead now drives a Z motor (both toolheads use their motor, so one image).
- Docs: config.md (steppers and the image), fw/README, docs/dev/11 table, docs/dev/12-status (in progress), proposal status and as-built section. AGENTS.md: check lines for socket-modules (printer config and board mode); the Manta MOT-SPI firmware lines build with `KISEKI_SOCKET_MODULES`.
- Build hashes: only the Trident's Manta among the repo configs (`trident-manta-ebb36.kdl` / `machines/bigfoot.kdl` main, now 0x80f00419b2a8e299); it needs a new image before its next bring-up. Hardware test: hwtest 346 (ksk-nxdj): the Trident's Manta image with M6..M8 unused (the first repo image to park motors; the unused-motor mechanism has not run on hardware). Nothing the firmware does with a register-bus driver changed.
- Fix round (review): an STM32G0 image with every motor unused (a stepper-less EBB36 or SKR) failed the tick-in-ram link check (step functions optimised out); build.rs now writes memory.x after the motor table and leaves the step path out of the RAM sections when no motor is driven, marking the image `__kiseki_no_motors` for check-tick-code.sh (firmware block builds and checks such an EBB36). `socket-modules` hashes canonically (parsed and re-rendered). Both loads refuse `unused-motors` naming a used motor at that line. `derive` refuses a motor past index 7 that no stepper uses (8-bit mask; no repo board has one) and `step-output "timed"` with no driven motor (build.rs too). The identity test is back to a stepper-less second toolhead (options equal but `unused-motors`).
- Deferred: pin macros (slices 2, 2b); the simulator marking derived unused motors unavailable (slice 3, ksk-bg41); a check-block image for the G0 UART + SPI mix (open in the proposal; only the fw-support test covers it).

