# Handoff: driver table slice 3, gated from boot, attach removed (ksk-bg41)

Branch `driver-table-3` (workspace `../kiseki-ws-driver-table-3`), one
commit on `main` at `4f788470` (slice 2). Safety-critical: decides when a
motor is gated. Review, fix round and a delta review are due.

## What is built

- **fw-core** (`link.rs`, `lib.rs`): `gated(motor)` is
  `hal.driver(motor).is_some() && !configured`, from boot, for every entry
  of the image's build-time driver table. `LMotor::attached`,
  `driver_attach`, `bus()`, `StepOutput::{comm_line, comm_spi}` and
  `DriverJob::socket` are gone. The rest of the gate (`driver_request`,
  `finish_driver_job`, `cancel_driver_job`, `driver_configured`) is
  unchanged.
- **kiseki-proto**: `kiseki/driver/attach` (0x16, retired, never
  reassigned), `DriverAttach`, `DriverError::{BoardDriver, BadAddress}`,
  `EnqueueError::SocketBusy`, `GroupError::SocketBusy`,
  `PinError::SocketBusy` removed. `SCHEMA_HASH` 0x676b10889b7a5b78 ->
  0xcc2634bfa22a7cb4. `PROTOCOL_VERSION` unchanged.
- **Firmware** (`hal.rs`): `driver()` = `board::DRIVER[motor]` (none in a
  `bench-stream` image); `DRIVER_ATTACH` no longer rendered
  (`tables.rs`). No pin, task or route change (kept small for the 2b
  rebase: only `hal.rs`, a doc line in `drivers.rs`, the render function
  and its tests in `tables.rs`, a doc comment in `driver_route.rs`).
- **Host**: `Client::attach_driver` gone; bring-up reads `driver/info` for
  every stepper and sets every driver up alike; a table/config mismatch
  says "rebuild the image: `cargo build-fw <printer config> --device
  <name>`". `kiseki-device driver attach` fails with a message naming
  `cargo build-fw` and board mode's `--config-node 'firmware {
  socket-modules ... }'`.
- **Simulator** (`kiseki-sim`): `SimResources::motors:
  Vec<Option<SimDriver>>` is the image's table (kind, address,
  `kiseki_fw_support::driver_route::Route`, UART bus number);
  `SimResources::from_device(device, modules, unused)` builds it like the
  firmware's resolver (its board refusals, not the chip-family rules);
  `line_chips`/`spi_chips` are the simulated hardware (every socket with a
  line holds a TMC2209, so a fitted module the config calls `plain` is
  simulated and never addressed). Jobs use the firmware's `job_route`.
  `kiseki-machine` `sim.rs` `image_drivers` derives modules and unused
  motors from the firmware view (as `derive`), plus test-only
  `SimOptions::unused_motors` (which drop modules on those motors: they
  stand for an image from another config).

## Deviations from the proposal / brief

- Simulator: `SimResources` keeps the name `motors` for the table (type
  changed to `SimDriver`) rather than a new `drivers` field; the simulated
  chips are separate fields. The simulator does not apply the chip-family
  refusals (Line on H7 only, Uart on G0 only), since simulated boards are
  not firmware targets; a test proves the tables equal for every buildable
  repo config instead.
- `check_stm32` in `kiseki-fwbuild` now wraps a public `resolve_stm32`
  that returns the build script's resolved tables (used by the new
  cross-check test).
- New hwtests 357 and 358 created here (the proposal put them in slice 4)
  because they are this slice's hardware claims; the attach-using hwtests
  only got a note (slice 4 rewrites them). Hwtest 355 also used `driver
  attach`; it is added to slice 4's list.
- `DriverConfig::socket` keeps its name (OPEN in the proposal).

## Choices for the user

1. Motors no stepper uses are now unavailable on the simulator too (the
   images already did this since slice 1): simulated configs that left a
   board motor unused and touched it by hand get `Unavailable`.
2. An `Spi` table entry without a simulated chip answers `NoReply` (as an
   absent module on hardware), where the simulator used to answer `NoBus`.
3. `kiseki-device driver attach` is kept as a word that answers with an
   error pointing at `cargo build-fw`, rather than "unknown subcommand".
4. Bring-up's mismatch messages ("the device's image has no TMC2209 for
   motor N ...: rebuild the image: `cargo build-fw <printer config>
   --device <name>`").
5. Every image must be rebuilt (schema hash changed); the Manta and every
   other device's build hash is unchanged.

## Tests

- fw-core `tests_driver`: `a_table_entry_is_gated_from_boot`,
  `host_loss_releases_and_keeps_the_flags`, `spi_entry_jobs_carry_the_kind`
  (attach tests removed; socket tests now use a table entry).
- `kiseki-machine` `tests/octopus.rs`
  `socket_modules_are_gated_from_boot_and_after_a_failed_setup`;
  `tests/tmc5160.rs` `every_table_driver_is_gated_before_setup` (Sovol Z
  line: ksk-pukh's regression test); existing tests adjusted (sockets 6/7
  unavailable, `failed_bringup` enables only available motors).
- Cross-checks: `kiseki-fwbuild` `tests/sim_table.rs` (18 devices),
  `kiseki-machine` `sim::tests::image_drivers_are_the_derived_build_options`.
- Gate removed (`gated` forced false): 6 fw-core and 4 e2e tests fail;
  restored.

## Check results

- `scripts/check-host.sh`: all passed (test-quick 2490 tests, 41 skipped):
  test-quick 2m 41s, clippy 12 s, total 3m 02s. (A first run failed one
  test, `failed_bringup::a_panic_during_bring_up_still_releases_the_started_devices`,
  which enabled motors that are now inert; fixed; that run's test-quick
  took 5m 38s.)
- Slow tests of the touched area (`--profile gate`): the two Trident mesh
  prints, both resonance towers, `switch_probe_at_a_nonzero_homing_position`:
  5 passed, 21 s.
- `scripts/check-fw-config.sh`: all passed, 9 s.
- `scripts/check-fw.sh` (normal set): all passed, total 3m 19s (eddy-usb
  23 s, f1-usb 17 s, ebb36-adxl345 15 s, zero-main-drv-spi 15 s + clippy
  13 s, eddy-usb clippy 13 s, manta-can-bridge 11 s, skr-i2c-exp1-4 10 s).
- Not run: Miri, `cargo test-gate`, `cargo test-realtime`, the full
  firmware set (landing gate).

## Not verified

Nothing on hardware: hwtests 357 (Manta socket modules gated from boot,
bigfoot) and 358 (Sovol Z line gated from boot).

## Remaining

Slice 2b (in parallel), slice 4 (docs sweep, hwtest rewrites including
355).

## Fix round (review: driver-table-3-review.md)

Squashed into the slice's one commit; no commit added.

1. **Stale configured flag after host loss (TMC5160).** Every driver
   setup now builds its bus with `MotorBus::for_setup`
   (`kiseki-host/src/tmc2209.rs`), used by `tmc2209::setup` and
   `tmc5160::setup`: after the idle check and the `driver/info` kind
   check it already made, a motor the device reports configured is
   marked unconfigured (`driver/configured` false) before the first
   register access. So a setup that fails anywhere, even at the
   TMC5160's first read, leaves the motor gated whatever an earlier
   session left. A motor already unconfigured (every fresh boot) costs
   no extra request: an unconditional request shifted bring-up by one
   round trip in virtual time and broke 9 recorded-stream tests
   (planner golden, shaping, stall tune, eddy), so it is conditional.
   Regression test: `kiseki-machine` `tmc5160::a_failed_resetup_after_host_loss_leaves_the_motor_gated`
   (the reviewer's experiment on the Sovol Zero sim); it fails without
   the fix (`configured: true`) and passes with it. Proposal section 5
   (setup-fails and host-loss rows) now says how the rule holds.
2. **Clippy.** The fw-core doc comment rewrapped, the `attach` arm in
   `kiseki-device` uses `.into()`; `cargo clippy --workspace
   --all-targets` reports no warnings.
3. **hwtest 357.** Step 1 now reads driver info 0..4 (M1..M5), enable
   0..4, unused sockets 5..7 (M6..M8).
4. **Stale attach docs.** `docs/tmc5160.md` (split paragraph, device
   side status note, SPI-bus paragraph) and `fw/README.md` bench table
   (`comm_line` gone).
5. **`hal.rs` `driver()` untested on the host.** Accepted, not moved:
   it is an unfiltered five-line lookup of `board::DRIVER` (whose
   content the `sim_table` cross-check covers); a reintroduced filter
   would be caught by hwtests 357 and 358. Moving the mapping into
   fw-support is a refactor beyond a fix round.
6. **No TMC5160 socket case in the derived-options check.**
   `sim::tests::image_drivers_are_the_derived_build_options` now also
   loads an Octopus with two TMC5160 socket modules and a TMC2209
   module and asserts the two TMC5160 modules were compared.
7. **`DriverError` indices.** Nothing to do (the reviewer agrees:
   covered by `SCHEMA_HASH`).

Not done: a host-level TMC2209 counterpart of the regression test (the
TMC2209 path cleared the flag already through its first write; the
shared `for_setup` covers both).

### Checks (fix round, run once)

- `scripts/check-host.sh`: cargo test-quick 2491 run, 2490 passed,
  1 failed, 41 skipped (2m 51s total): the one failure is
  `sensorless::halt_during_the_sensorless_z_approach_keeps_every_z_motor_enabled`,
  "missing `format-version`" reading `machine-sensorless-z/printer.kdl`:
  the known flake ksk-mzha (three tests write one file). `sensorless`
  alone: 28 passed. The script stops there, so its remaining steps ran
  by hand: doc-tests, clippy (0 warnings), fmt, the no_std cross-build
  all passed (22 s together).
- `scripts/check-fw-config.sh`: all passed, 31 s.
- `scripts/check-fw.sh` (normal): all passed, 4m 10s (skr-timed 36 s,
  manta-can-bridge 24 s, trident-tool 22 s, g0-uart-spi 19 s, f1-usb
  14 s, skr 12 s, manta-sockets 11 s, zero-toolhead-lis2dw 11 s,
  skr-timed clippy 11 s, tick-code 11 s, ebb36 images 10 s each).
