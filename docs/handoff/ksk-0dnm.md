# Handoff: driver table slice 2, one driver task (ksk-0dnm)

Branch `driver-table-2` (workspace `../kiseki-ws-driver-table-2`), one
commit on `main` at `99d2d119` (the H750 CAN bridge), rebased once with
doc-only conflicts (AGENTS.md index line, dev/12-status Sovol row,
fw/README Sovol drivers paragraph; both sides kept).

## What is built

- `fw/kiseki-fw-stm32/src/drivers.rs`: one task for every driver job.
  `drivers::Transports` holds what the image builds (UART driver bus,
  lines' TIM6/TIM7/DMA2 and per-motor lines, the declared SPI bus and
  per-motor chip selects, each under its cfg). The loop waits for outbox
  room, takes fw-core's job under the link lock, dispatches by
  `kiseki_fw_support::driver_route::job_route(&board::DRIVER_ROUTE, motor,
  kind.spi())` (host-tested), runs the unchanged transaction
  (`driver_bus::transact`, `socket_bus::transact`, `driver_spi::transact`),
  waits for room and finishes the job. A failed transport answers `Bus`;
  no route, or a chip the route cannot carry, `NoBus`.
- build.rs: cfgs `drivers`, `driver_uart`, `driver_lines`, `driver_spi`,
  `driver_spi_hw` from the table's routes; the two one-driver-task
  refusals are gone (ksk-4oze completed); the USART interrupt is bound only
  with a `Uart` entry.
- Pins (rendered by `tables::driver_table_render`, taken in `main.rs`
  right after the power outputs are held): `driver_cs!` push-pull high per
  `Spi` entry (soldered `cs=` or a socket module's comm pin),
  `driver_lines!` input pull-up per `Line` entry, `parked_cs!` high for
  unused soldered SPI drivers while their bus is selected,
  `idle_comm_pins!` input pull-up for every comm pin without an entry
  (unused motors' included).
- hal.rs: `StepOutput::driver` = table entries not on a comm pin;
  `comm_line` = comm pin with an entry (`DRIVER_ATTACH`); `comm_spi` = that
  entry is `Spi`.
- Old constants and macros (`DRIVER_ADDRESS`, `DRIVER_SPI`, `SOCKET_SPI`,
  `SOCKET_LINE*`, `socket_lines!`, `driver_spi_cs!`,
  `driver_spi_parked_cs!`) removed; `DRIVER_ATTACH`, `DRIVER_PINS` added.

## Deviations from the proposal / brief

- `tables::Motor`'s input fields (`driver_address`, `comm_pin`, `spi_cs`,
  `socket_spi`) stay: the resolver reads them (smaller option).
- `DRIVER_ATTACH` is a new transitional constant (slice 3 removes it with
  attach).
- `tables::socket_lines` (comm pins of used motors refused off the H7) is
  kept as is; the resolver's `Line` refusal covers modules.
- Site `SocketBus` kept in the statistics list, no longer marked.

## Choices for the user

1. Attach is now refused `NoBus` on a socket the image has no module for
   (before: accepted on any socket line), and `Tmc5160` only on an `Spi`
   entry. Board-mode bench images need `firmware { socket-modules ... }`
   for any socket attach (hwtests 122, 329, 330 noted).
2. A TMC2209 attached to an `Spi` socket entry is accepted by fw-core; its
   jobs are answered `NoBus`.
3. The job's TMC2209 address is the attach's, not the table's (so the
   Sovol Z address test of hwtest 340 still works).
4. A transport no entry uses is not built: an Octopus/Manta image without
   socket modules has no line hardware and no driver task; an EBB36 image
   whose motor is unused does not open its USART.
5. Unused motors' comm pins are pulled up from boot (decision 3 applied to
   inert sockets and the Sovol toolhead's unused E line PA12 too).
6. Parked soldered chip selects are held high whenever the driver bus is
   selected (before: only when the driver task ran).
7. The drivers' pins are taken right after the power outputs, before the
   clock/boot checks' log lines and before the link starts.

## Tests

- `kiseki-fw-support`: `driver_route::tests::route_selection`;
  `tables::tests::driver_table_pins` (Manta mix, MOT-SPI without modules
  and `spi_bus_open`, Sovol main with X or Z unused, SKR); the SPI bus
  tests follow the new rendering (372 pass: + `driver_route::tests::transport_per_route_and_motor`, `tables::tests::unused_driver_bus_pins_idle`).

## Check results (on the rebased commit)

- `cargo test-quick`: 2454 passed, 41 skipped.
- `cargo test --workspace --doc`: ok.
- `cargo clippy --workspace --all-targets`: no warnings.
- `cargo fmt --check` (root and fw): clean.
- thumbv6m + thumbv7m device-crate build: ok.
- Every `cargo build-fw` line of AGENTS.md: 12 commands, all rc 0.
- Firmware block (all 59 steps, with the new lines): all rc 0; clippy steps
  without lint warnings; `check-tick-code.sh` green on every image it runs
  on, the G0 fixture included.
- Miri and `cargo test-gate`: not run (landing gate).

## Image sizes (`llvm-size` text + data, bytes; before -> after)

| image | flash | RAM |
|---|---|---|
| SKR (`cargo build --release`) | 134 756 -> 134 768 | 27 380 -> 27 380 |
| EBB36 (`build-small`) | 89 036 -> 88 764 | 13 392 |
| EBB36 tool (`cargo build-fw trident --device tool`) | 89 372 -> 89 100 | 13 392 |
| Sovol main | 134 880 -> 134 824 | 29 156 -> 29 172 |
| Sovol main + DRV-SPI | 136 616 -> 136 628 | 29 180 -> 29 204 |
| Manta MOT-SPI, M1=tmc2209,M2=tmc5160 | 144 312 -> 144 304 | 47 332 -> 47 404 |
| Octopus H723, no modules | 141 656 -> 135 480 | 47 248 -> 39 560 |
| G0 fixture (UART + SPI, new) | 114 688 | 16 428 |
| Octopus mixed modules (new) | 143 972 | 47 388 |

Build hashes: unchanged (no build option changed).

## Not verified

Nothing here has run on hardware: hwtest 354 (SKR/EBB36 UART bus through
the one task) and 355 (Manta: TMC2209 line and TMC5160 module in one
image, CS high from boot, module-less comm pins pulled up); hwtest 341
now also covers the Sovol's task.

## Remaining

Slices 2b (comm-pin-idle), 3 (gated from boot, attach removed) and 4
(docs sweep, hwtest rewrites). Note: `main` now has two beans titled
hwtest 346 (ksk-nxdj from slice 1 and the H750 bridge's ksk-be59); not
touched here.

## Fix round

- Minor 1: `driver_uart!`/`DRIVER_BUS` are rendered only when a `Uart`
  entry exists (so no unused macro/import/const); the bus pin(s) of a
  declared bus no entry uses join `idle_comm_pins!` (input, pull-up; PA15 on
  the EBB36 with `E` unused). Test `tables::tests::unused_driver_bus_pins_idle`;
  two older render tests now run `driver_table` first. AGENTS.md:
  `KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_UNUSED_MOTORS=E cargo clippy-small`;
  zero warnings.
- Minor 2: simulator left as is; the difference is stated in the proposal's
  "As built: slice 2"; note added on ksk-bg41.
- Minor 3: test config `full/manta-mot-spi` (clippy, no modules).
- Note 4: `driver_route::dispatch` plus a `Transports` trait (fw-support);
  `drivers.rs` implements the trait; test `transport_per_route_and_motor`
  (recording fakes: route -> transport and motor index, refused jobs run
  nothing). The older test `dispatch` is renamed `route_selection`.
- Note 5: counts fixed (12 commands, 59 steps).
- Choices for the user: none new.
- Checks (once): `cargo test-quick` 2454 passed, 41 skipped; doc-tests ok;
  clippy workspace no warnings; fmt clean; thumbv6m/thumbv7m ok; every
  `cargo build-fw` line rc 0; full firmware block rc 0, no rustc or clippy
  warning, fw-support 372 passed.
- Commit: 53e7cde3 squashed (bookmark `driver-table-2` now 5a51d012), on
  `main` 99d2d119, not rebased; no commit conflicted.
