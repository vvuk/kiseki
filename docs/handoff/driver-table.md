# Handoff: driver table design pass (2026-12-08)

Proposal: `docs/driver-table-proposal.md` (design accepted 2026-12-08, nothing built).
Beans: feature ksk-upb1; slices 1 ksk-2056, 2 ksk-0dnm, 2b ksk-d7w0 (comm-pin-idle), 3 ksk-bg41, 4 ksk-qu3g (blocked-by chain). ksk-pukh scrapped.
Notes appended to ksk-4oze (retired by slice 2) and ksk-2g0h (moot after slice 3).
Pointers to the proposal added in protocol.md, tmc2209.md,
tmc5160.md, board-definition.md, config.md, dev/06; AGENTS.md docs index row.

## Slices

1. The table at build time: `socket-modules` option (kiseki-board), FirmwareView reads
   socket modules and derive sets it (kiseki-config), board-mode node (kiseki-fwbuild),
   fw-support `driver_table` resolver, build.rs emits DRIVER / DRIVER_ROUTE (unused yet). ~600 lines.
2. One driver task: fw-stm32 `drivers.rs`, dispatch by route; lifts the one-task refusals
   (ksk-4oze). ~500 lines, mostly moved.
3. Gated from boot, attach removed: fw-core, proto (SCHEMA_HASH), sim, host, kiseki-device,
   e2e tests. Covers ksk-pukh. Safety-critical: delta review. +400/-700.
2b. comm-pin-idle (section 2.4): firmware { comm-pin-idle "M2=low" ... }, build option, checks. ~250 lines.
4. Docs sweep and hwtests (rewrite 122, 329, 330, 339, 340, 341, 149; two new).

Overlap: ksk-nadl (build.rs, spi_open.rs) should land first or slice 1 rebases on it.

## Decisions (user, 2026-12-08)


1. Motors no config stepper uses are inert slots automatically (derived
   `unused-motors`; board mode adds none).
2. Board mode names socket modules with `firmware { socket-modules
   "M0=tmc2209" ... }`, accepted in board mode only.
3. Comm pins of sockets with no module are inputs with pull-up from boot
   by default, and the config can declare another state per pin (syntax
   in section 2.4: `comm-pin-idle`, slice 2b).
4. An SPI module's chip select in a socket is push-pull high from boot.
5. ksk-pukh is scrapped; slice 3 covers it.
6. The `SocketBusy` wire variants are removed in slice 3.
7. Slices 1, 2, 3 and 4 land separately (2b added for decision 3).

The constraints among these (drivers fixed at build time from the printer
config, no runtime attach, only the config's drivers in an image, unused
motors inert, every in-table driver's motor gated from boot) are recorded
in [decisions.md](decisions.md).

OPEN (to settle in the build): whether the
G0 UART + SPI mix gets an image in the check block before a real board
needs it (no repo board has it; only the fw-support test covers it); the
`DriverConfig::socket` rename.
