# Handoff: ksk-kery, declared buses for the eddy probe (I2C) and the accelerometer (SPI)

Branch `declared-buses` (workspace `../kiseki-ws-declared-buses`), on `main`
a8af5d98 (configs/machines). User decision 2026-12-08 in `docs/decisions.md`
("Boards, firmware build, flashing"), now built for I2C and the accelerometer.

## Syntax as built

```kdl
// Eddy USB (a board probe): the bus is declared and named, `from=` too
i2c-bus "ldc-i2c" from="eddy:LDC-I2C"                 // settings overridable: { speed-khz 100 }
eddy-probe "probe" from="eddy:LDC" bus="ldc-i2c" { ... }

// a probe on header pins (unchanged)
i2c-bus "probe" scl="main:EXP1.4" sda="main:EXP1.5"
eddy-probe "eddy" bus="probe" { ... }

// EBB36 accelerometer
spi-bus "accel" from="tool:SPI2"
accelerometer "toolhead" from="tool:ADXL345" bus="accel"
```

Build options: `KISEKI_I2C_BUS` / `i2c-bus` (board i2c-bus name or
`<scl>,<sda>`; build-fw writes the board bus name or `@PB8,@PB9`), and
`KISEKI_SPI_BUS` / `spi-bus` also selects the accelerometer when it names
the accelerometer's board bus. `KISEKI_EDDY_PROBE` and `KISEKI_ACCELEROMETER`
are removed (refused, naming the replacement). Both are derived from the
declaration alone. build-fw reads no bus details from eddy-probe or
accelerometer nodes.

Is an eddy-probe option still needed? No. In this firmware the I2C bus
exists only for the LDC1612 task, so "an I2C bus" means "the probe on it".
The same goes for the accelerometer: its CS pin and chip come from the
board's `accelerometer` resource on the declared bus.

## Structure

- `kiseki-board::build_options`: `I2cBus` key, the two removed keys in
  `REMOVED`, and `i2c-bus off` folded to unset.
- `kiseki-config`:
  - `i2c_bus.rs`: `I2cBus` is now public (`I2cBusConfig`), with
    `option_value`, one per device. It is in `PrinterConfig::i2c_buses` and
    `FirmwareView::i2c_buses`.
  - `eddy_probe.rs`: `bus=` always. On a `from=` probe, `bus=` must be the
    bus declared on the board probe's bus.
  - `accelerometer.rs`: `bus=` is required and checked against the
    declared buses.
  - `spi_bus.rs`: a bus is allowed on the drivers' wires or on an
    accelerometer's board bus. The stepper bus check is factored out as
    `check_stepper_bus`, shared by the full load and the firmware view.
  - `parse.rs`: in firmware mode `stepper` is read for `motor=` and
    `driver` only.
  - `firmware_options.rs`: the derivation.
- `kiseki-fwbuild`:
  - `check_stm32` runs `spi_bus_accelerometer`, `select_driver_spi`,
    `eddy_probe_bus` and `accelerometer` as the build script does.
  - Board mode generates `i2c-bus "<board bus>" from="main:<board bus>"`
    next to the board's probe.
- `fw`:
  - `tables::eddy_probe_bus`: unset means no bus.
  - `tables::spi_bus_accelerometer` (new).
  - The STM32 `build.rs` selects the bus from the options.
  - The RP2040 `build.rs` builds the bus only with `KISEKI_I2C_BUS=<board
    bus>` and refuses `KISEKI_SPI_BUS`.

## Choices for the user

1. **No default I2C bus.** A direct `cargo build --release` for the SKR no
   longer opens I2C1 on PB6/PB7, and `cargo build-rp` no longer opens the
   Eddy USB's bus: the bare RP2040 image has no probe. The AGENTS.md lines
   now pass `KISEKI_I2C_BUS=LDC-I2C` for the UF2.
2. **Board probes declare their bus too.** `from=` alone is now refused.
   The error suggests a printer bus named after the board bus in lower
   case (`ldc-i2c`).
3. **Generated bus in board mode.** Board mode declares the board probe's
   bus under the board bus's own name (`i2c-bus "LDC-I2C"`), so a
   `--config-node` of the same name overrides its settings. A user's own
   same-named probe must declare its bus itself.
4. **One I2C bus per device.** This is a new refusal.
5. **One SPI bus per device.** It serves either the drivers or the
   accelerometer, never both. Both on one bus is refused by the loader and
   the build; bean ksk-lcxp holds the two possible designs (a shared bus
   behind a mutex, or two options).
6. **Which SPI buses may be declared.** An `spi-bus` is accepted on the
   drivers' wires, or by `from=` on a board bus that an accelerometer is
   on. A board bus that carries neither is refused, naming the buses that
   do (example: the EBB36's SPI1, used by the PT100 amplifier). The brief
   said "any board SPI bus"; I took the smaller option. Opening a bus that
   nothing in the firmware uses has no purpose.
7. **Pin form on the accelerometer's wires.** It is refused: the sensor is
   read with hardware SPI and DMA.
8. **Pin values in the I2C option.** `cargo build-fw` writes the pin form
   as MCU pins (`@PB8,@PB9`), as `spi-bus` does, not as written
   (`EXP1.4,EXP1.5`). Equal wiring gives one hash.
9. **RP2040 takes a board bus only.** The RP2040 image accepts a board
   `i2c-bus` by name, not pins.
10. **What build-fw checks.** It now refuses the bus errors the host
    refuses: a TMC5160 without its bus, an unknown `bus=`, the wrong bus,
    and a missing `bus=` on a probe or accelerometer. It reads only
    `motor=` and `driver` of each stepper, so a PLACEHOLDER elsewhere in a
    stepper still builds. Other host refusals stay `kiseki-printer
    check`'s.

## Hashes

- **Board hashes:** none changed.
- **Build hashes:** every STM32G0 and RP2040 image changed, because the
  option text changed: `eddy-probe "off"` is gone and `i2c-bus` is added.
  STM32H7 images are unchanged.

| image | hash at ksk-kery |
|---|---|
| ender3 fixture `main` | 0x9a2f4701658a4b90 (pinned `PIN_SKR`) |
| ender3-skr-mini-eddy and deadender `main` | 0xe43f374c674f523b |
| ender3-skr-mini-eddy and deadender `eddy` | 0x20a709de56ac6d9d |
| trident and bigfoot `tool` | 0xa39116f63d695821 (pinned `PIN_TOOL`) |
| trident `main` (H723) | 0xd3b83a8de63f346e (unchanged) |

Every G0 and RP2040 board on the bench needs a new image before it
connects.

## Tests

Added or changed:

- kiseki-board: removed-option refusal, rerun lines, canonical `off`.
- fw-support: `spi_bus_option_selects_the_accelerometer`, and
  `eddy_probe_bus_choices` with no default.
- kiseki-config board_probe: `from=` without a bus, and the wrong bus, in
  both the full load and the view.
- kiseki-config config: one I2C bus per device, and the accelerometer bus
  refusals.
- kiseki-config firmware: the accelerometer option is `spi-bus`, and a
  stepper in the view skips placeholders.
- kiseki-fwbuild printer: the I2C option, an unused declared bus, no bus;
  a TMC5160 that is undeclared, unnamed or misnamed is refused; an
  accelerometer without its bus is refused.
- kiseki-fwbuild tool: the board-mode bus, removing the probe and its bus,
  pinned hashes.
- kiseki-machine and kiseki-printer: tests moved to `bus=`.

## Check results

- `cargo test-quick`, final run: 2429 of 2430 passed. The one failure was
  `kiseki-printer::monitor_proxy the_head_is_rewritten_and_bytes_pass_both_ways`,
  which passed when run alone. This branch does not touch the monitor
  proxy; I opened bug ksk-wpu5 for it. The previous full run, before the
  docs, passed 2430 of 2430.
- `cargo test --workspace --doc`: ok.
- clippy (workspace, all targets): clean.
- `cargo fmt --check`: clean, host and `fw/`.
- thumbv6m build: ok.
- Every AGENTS.md `cargo build-fw` line passes, including the new I2C and
  accelerometer lines, the machines lines and the real EBB36 tool image.
- The full firmware block passes: every image, tick-code guards, every
  clippy, the UF2, and fw-support tests (327 passed).
- The EBB36 image with the probe and the accelerometer is 114 492 B text,
  unchanged.
- Slow tests for the eddy, z-tilt eddy, config mutation, Trident eddy mesh
  and accel_share areas: 31 of 31 passed.
- Not run: Miri and the gate (per the brief).

## Not verified

- No hardware run. On hardware the only change is which option opens the
  bus; the code after the bus is open is the same.
- hwtest 342 (ksk-p48z) reflashes deadender and checks that the probe
  still works.

## Remaining

- ksk-lcxp: a shared SPI bus, or two buses per device.
- ksk-6xhh: Sovol Zero driver declarations, blocked by ksk-4oze. The
  status docs now point at it.
- ksk-wpu5: the flaky test above.
- The open hwtest beans' setup lines were updated to the new syntax.
- Historical proposals (board-mode, firmware-build tables, measurement
  logs) keep the old option names as history.

## Fix round

Review: findings 1 to 8 of the declared-buses review.

1. Fixed. User guide ch. 3: a board probe names its declared bus with
   `bus=`; speed and pull-ups go on that same `i2c-bus` node. No test
   pattern loads guide examples, so every KDL block of ch. 3 was checked by
   hand (`kiseki-printer check`, each block over an example config). Also
   changed the probing example's `lift 2.5` to `lift 5` (2.5 is refused
   next to the Trident's `z-tilt`). The `bridge` fragment is refused on this
   base only because the bridge firmware is on the newer `main`.
2. Fixed in `fw/README.md`, `docs/rp2040.md`, `docs/development.md` and the
   `kiseki-device bootloader` hint: `KISEKI_I2C_BUS=LDC-I2C`.
3. Fixed. The `fw/README.md` comparison table is marked as history, with
   the commands as measured, and says the RP2040 row no longer holds.
4. Fixed: the refusals of `sensor=` and `scl=`/`sda=` on the probe spell
   out the `i2c-bus` to declare (tests in
   `kiseki-config/tests/board_probe.rs`). With `from=` on the same node the
   board bus name stays a placeholder: the parser has no board there.
5. Not changed (follows the decision). Choice for the user: an `spi-bus` on
   the accelerometer's board bus builds the ADXL345 task in even with no
   `accelerometer` node.
6. Not changed: the AGENTS.md firmware block links a probe image
   (`KISEKI_I2C_BUS=LDC-I2C cargo build-rp` and its UF2). The probe-less
   RP2040 image is only type-checked, by `cargo clippy-rp`.
7. Removed the build-status sentence from `docs/decisions.md`.
8. Left to the integrator; not rebased (base `main` a8af5d98).

Check results (once, on the final tree): `cargo test-quick` 2430 passed, 41
skipped; doc-tests ok; clippy and fmt clean; thumbv6m build ok; every
AGENTS.md `cargo build-fw` line ok; the whole firmware block ok (fw-support
327 passed). Not run: Miri, gate, realtime, slow tests.

Fixes squashed into the code commit (change uxyswkwp) and the docs commit
(change mnqpnurs); no new commits, none conflicted.

## Fix round 2 (user decisions 2026-12-08)

These supersede, above: "Is an eddy-probe option still needed" for the
accelerometer, choices 6 and 7, the removal of `KISEKI_ACCELEROMETER`, and
fix-round item 5.

1. The ADXL345 task is built only with an `accelerometer` node. Option
   `accelerometer` (`KISEKI_ACCELEROMETER=<board resource>`) is back, and
   carries no bus detail; the bus is the `spi-bus` option. The option
   without its bus is a build error. A direct EBB36 build now needs both
   variables.
2. `spi-bus ... from=` takes any board SPI bus. A bus no task drives is
   opened (`tables::spi_bus_open`, `fw/kiseki-fw-stm32/src/spi_open.rs`:
   embassy blocking SPI, mode 0, 1 MHz, or plain GPIOs for a `gpio` bus;
   no transfer, no chip select driven). H723 pin table: SPI3 added.

Pin form: the rule is unchanged (only the driver bus's wires, bit-banged),
so a bus nothing uses can be declared by `from=` but not by its pins. That
is the one asymmetry; the refusal names the `from=` to write. RP2040 still
refuses any `spi-bus` (no repo RP2040 board has one).

New tests: `a_declared_bus_nothing_drives_is_opened` (fw-support); bus
without accelerometer gives no `accelerometer` option, EBB36 `SPI1`
accepted (kiseki-config, kiseki-fwbuild). AGENTS.md: resolve line for the
option's absence and presence; EBB36 `SPI1` and Manta `SPI3` build and
clippy lines.

Check results: `cargo test-quick` 2430 passed, 41 skipped; doc-tests,
clippy, fmt, thumbv6m ok; every `cargo build-fw` line ok; whole firmware
block ok (fw-support 328 passed). Not run: Miri, gate, realtime, slow
tests; no hardware. A first test-quick call hit its time limit while also
compiling; compiled first and re-run.

For the integrator: `main` has F103 and an H750 `DRV-SPI` line this base
lacks; check `spi_open.rs` builds there (add an F1 pin check if an F1
board declares a bus).

## Rebase onto `main` (CAN bridge, STM32F103, Sovol Zero drivers)

The hardware test is now 342 (`main` took 333 to 341). ksk-6xhh is scrapped:
`main`'s ksk-on50 declares the Sovol Zero drivers, so the status docs keep
`main`'s text. On the STM32F103 an `i2c-bus` is refused as the eddy probe was.
