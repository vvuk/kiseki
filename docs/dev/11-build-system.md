# 11. Build system

The host crates build with plain Cargo and need nothing special. This chapter
is about the firmware build: how one crate becomes an image for a particular
board, what the options are, and what it would take to add a board or a chip.

The user-facing reference, with every command and option, is
[`fw/README.md`](../../fw/README.md) and the user guide's
[Building firmware](../user/02-building-firmware.md). This chapter explains
the mechanism.

## Two workspaces

The repository root is the host workspace. `fw/` is a separate workspace with
its own lock file, target directory and `.cargo/config.toml`, because it
builds for a different target with a size-tuned profile and must not be
pulled into `cargo test --workspace`.

`fw/.cargo/config.toml` sets the default target (`thumbv6m-none-eabi`), the
`probe-rs` runners, the log level, and one alias per chip family and profile:

| alias | expands to | for |
|---|---|---|
| (none) `cargo build --release` | default target, default feature `stm32g0b1re` | G0 boards with more than 128 KiB flash |
| `cargo build-small` | `build --profile release-small` | G0 boards with 128 KiB or less |
| `cargo build-h7` | `build --release --target thumbv7em-none-eabihf --no-default-features --features stm32h723ze` | H723 boards |

Matching `clippy-small`, `clippy-h7`, `run-small` and `run-h7` exist.

The Rust target and the chip feature have to be chosen before `build.rs`
runs, so Cargo cannot derive them from the board file. Instead `build.rs`
checks them against the board file and, when they do not fit, fails with the
command that does.

## From board file to image

```mermaid
flowchart TB
    BF["configs/boards/id.board.kdl"]:::host --> KB["kiseki-board:<br/>load, validate, resolve"]:::host
    ENV["KISEKI_* variables"]:::host --> KB
    KB --> T["fw-support tables:<br/>resources to code"]:::host
    T --> BR["board.rs:<br/>constants, pin macros"]:::device
    KB --> MX["memory.x, size_budget.x,<br/>RAM-code sections"]:::device
    KB --> CFG["cfg flags:<br/>chip_family, link_usb, ..."]:::device
    BR --> IMG["firmware ELF"]:::device
    MX --> IMG
    CFG --> IMG
```

[`fw/kiseki-fw-stm32/build.rs`](../../fw/kiseki-fw-stm32/build.rs) `main`
does this, in order:

1. **Load the board file** named by `KISEKI_BOARD` (default the SKR Mini E3
   V3.0) with `kiseki_board::Board::load`. A board marked `simulated #true`
   is refused.
2. **Resolve the device instance** (`Board::resolve` with `DeviceChoices`):
   one firmware image is built for one link, one bootloader layout and one
   flash size, taken from the board file unless `KISEKI_LINK`,
   `KISEKI_BOOTLOADER` or `KISEKI_FLASH_KIB` override them.
3. **Pick the chip family** from the board's `mcu`
   (`kiseki_fw_support::chip::Family::of_chip`) and check the Rust target and
   the chip feature against it.
4. **Check the optimisation level** against the flash size
   (`check_opt_level`).
5. **Generate `board.rs`** into `OUT_DIR`: constants (`BOARD_ID`,
   `BOARD_HASH`, `MOTOR_COUNT`, `MAX_STEPS_PER_TICK`, `SAFE_LEVELS`, ...) and
   macros that expand to the pin objects of this board (`motor_pins!`,
   `inputs!`, `hold_power_outputs!`, `usb_parts!`, ...). The mapping from
   board resources to code is in `kiseki_fw_support::tables` (feature
   `build`), which is host-tested.
6. **Emit `cfg` flags** that select code: `chip_family`, `link_usb` or
   `link_can`, `eddy_probe_bus`, `driver_bus` or `socket_bus`, `driver_bus_wiring`,
   `tick_in_ram`, `small_flash`.
7. **Generate the linker scripts**: `memory.x` (flash origin after the
   bootloader, RAM, and for Katapult builds a region for the bootloader
   request word in the last 8 bytes of RAM), `size_budget.x` (the size
   assertion), and the section that places the tick's code in RAM.

`src/main.rs` includes the generated file as `mod board`. Board differences
are therefore data: no board has its own source file.

The hash reported at identify (`board::BOARD_HASH`) is the *device build
hash* of the resolved device instance (`Device::build_hash`): the board
file's hash combined with the name of the chosen link, because the input
table and other indices depend on both. `kiseki-cli board check FILE` prints
the board hash and that base device build hash for each link. The hash an
image reports folds the firmware-shaping build options on top
(`BuildOptions::build_hash`, `docs/protocol.md`): the host computes the same
value from the printer config with the function the tool derives its options
with, so an image built with other options than the config asks for is refused
at connect.

## Build options

All are environment variables read by `build.rs`. Each is described with its
values in the user guide; this table is the complete list.

| variable | selects |
|---|---|
| `KISEKI_BOARD` | the board file (an id or a path) |
| `KISEKI_LINK` | `usb` or `can`; one link per image |
| `KISEKI_BOOTLOADER` | `none` or `<kind>@<offset>` |
| `KISEKI_FLASH_KIB` | total flash size |
| `KISEKI_CAN_BITRATE` | CAN bit rate; bit timing is derived at build time (`kiseki_fw_support::can_timing`) and must be exact |
| `KISEKI_DEVICE_ID` | a fixed device id instead of one derived from the chip's unique id |
| `KISEKI_STATUS_PIN` | status LED pin |
| `KISEKI_SPARE_PINS` | header pins exposed to the host as toggle pins |
| `KISEKI_UNUSED_MOTORS` | steppers kept as inert slots |
| `KISEKI_EDDY_PROBE` | the eddy probe's I2C bus |
| `KISEKI_WATCHDOG` | independent watchdog on or off |
| `KISEKI_HEAT_WITHOUT_WATCHDOG` | allow heating in an image without a watchdog |
| `KISEKI_TICK_IN_RAM` | run the motion tick from SRAM or flash |
| `KISEKI_OPT_LEVEL` | the optimisation level an experiment expects |
| `KISEKI_SIZE_BUDGET_PCT` | the size budget, for an experiment |

Cargo features of the firmware crate select a chip (`stm32g0b1re`,
`stm32g0b1rc`, `stm32g0b1cb`, `stm32h723ze`; exactly one), measurement images
(`bench-stream`, `bench-lean`, `tick-profile`) and hardware-test images that
inject one failure each (`panic-test`, `watchdog-test`, `slow-tick-test`,
`refused-tick-test`, `boot-*-test`, `log-flood-test`).

## Profiles and optimisation level

| profile | level | used for |
|---|---|---|
| `release` | 2 (speed), fat LTO, one codegen unit | boards with more than 128 KiB flash |
| `release-small` | `s` (size) for the firmware and its dependencies; `kiseki-motion-eval` stays at 2 | boards with 128 KiB or less (EBB36) |

`build.rs` reads the level Cargo built with and fails if it does not fit the
board's flash size. Under fat LTO a per-package level only holds for
non-generic code; `kiseki-fw-core` is generic over the HAL, so it is compiled
at the firmware crate's level, the motion tick included. That is why the
small profile's tick is slower and is measured separately
(`fw/README.md`, "Optimisation level per board").

On 128 KiB boards the device state lives in a zero-initialised static
(`small_flash`), which keeps its initial image out of flash.

## Size budget

The link fails when an image uses more than 85 % of its flash region (90 % on the EBB36)
(`SIZE_BUDGET_PCT`; an `ASSERT` in the generated `size_budget.x`). The point
is that growth is noticed when it happens and not when the image stops
fitting.

Exceptions are listed in `SIZE_BUDGET_EXCEPTIONS`, each a debt with a bean.
There is one today: the EBB36 image with the eddy probe has its budget
switched off (bean ksk-01vg). Sizes of the images built while writing this
guide are in chapter 12.

## Tick in RAM

`mcu { tick-in-ram #true|#false }` in the board file, or `KISEKI_TICK_IN_RAM`
for one build; default on for the STM32G0, off and unsupported for the H723.

`build.rs` `ramtext_sections` generates an output section whose run address
is the start of RAM and whose load image is in flash right after the vector
table. The functions are named by their mangled symbol paths
(`RAMTEXT_FUNCTIONS`), each with a linker `ASSERT` that it matched, so a
rename or a function the compiler inlined away fails the link instead of
silently running from flash. No source attribute is needed and fw-core is
untouched. `ramtext::init` copies and verifies the code at boot (chapter 5).

## Chip families

Everything chip-specific sits behind the items listed in
[`src/chip/mod.rs`](../../fw/kiseki-fw-stm32/src/chip/mod.rs): the clock
tree and its crystal-free fallback, the GPIO blocks for the early safe
levels, the watchdog, the reset cause, the USB driver, the thermistor ADC,
the checks before and after init, and the interrupt priorities.

| family | file | chips | target | notes |
|---|---|---|---|---|
| `g0` | `chip/g0.rs` | STM32G0B1 (RE, RC, CB packages are one die) | `thumbv6m-none-eabi` | 64 MHz, device tick 8 MHz, USB from HSI48, FDCAN |
| `h7` | `chip/h7.rs` | STM32H723 | `thumbv7em-none-eabihf` | 400 MHz, device tick 8 MHz, USB only; no CAN, no probe bus yet |

Board files for the Octopus V1.1 with F407, F429 and F446 chips exist in
`configs/boards/`, but there is no F4 chip family in the firmware, so they cannot be
built (bean ksk-rm47).

## Adding a board

For a board with a supported chip no code changes:

1. Write `configs/boards/<id>.board.kdl` (format:
   [`docs/board-definition.md`](../board-definition.md)); `based-on` can
   derive it from an existing file. Check it with
   `kiseki-cli board check configs/boards/<id>.board.kdl`.
2. Build with `cargo build-fw <id> --board` (the development path: `KISEKI_BOARD=<id>` and the family's command in `fw/`).
3. Add the image to the check block in `AGENTS.md` and to `fw/README.md`.
4. Add entries to the hardware test queue for the board's first power-up.

Constraints the build enforces today: a G0 board must have all STEP pins on
one GPIO port; at most four heaters, four fans and four ADC channels are
exposed on the wire (`THERMAL_WIRE_MAX`); a `uart` link fails the build.

## Adding a chip family

1. `kiseki_fw_support::chip`: the family, its target, RAM and GPIO ports.
2. A Cargo feature for the chip and aliases in `fw/.cargo/config.toml`.
3. `src/chip/<family>.rs` providing the items of `chip/mod.rs`.
4. A step-slot cost model in `kiseki_fw_support::step` for the step limit.
5. Verify the interrupt priority scheme on the new core
   (`kiseki_fw_support::irq_prio`).

Another vendor's chips would get their own firmware crate (for example
`kiseki-fw-rp2040`) next to `kiseki-fw-stm32`, reusing `kiseki-fw-core` and
`kiseki-fw-support`. A dual-core chip must not enable `kiseki-fw-support`'s
`single-core` feature: `IrqCell` is only sound on one core.

## Invariants

| invariant | why |
|---|---|
| a firmware image is built from exactly one board file and one device instance | the device build hash identifies the pin and input numbering both sides use |
| target, chip feature and optimisation level are checked against the board file | a wrong combination must fail at build time with the right command |
| the size assertion is part of the link | an image that is too large must not be produced at all |
| every function placed in RAM is asserted to exist | a silent fall back to flash would hide a regression |
| boards differ only in generated data | no per-board code paths to keep in step |

## The firmware build tool

`cargo build-fw` (root `.cargo/config.toml` alias to `run -q -p kiseki-fwbuild --`) resolves a board file and flags into an options file (`kiseki_board::build_options`, passed as `KISEKI_BUILD_OPTIONS`) and runs cargo in `fw/` with the crate, target, chip feature and profile of `kiseki_board::build_target`; the aliases above stay for development (the check block builds them directly; `docs/development.md`). The build hash an image reports folds the resolved firmware options in (`BuildOptions::build_hash`), so the host refuses an image built with other options than the printer config asks for. See `docs/firmware-build-proposal.md` (slice 2 as built) and `fw/README.md` "The build tool". `--flash` hands the built image to `crates/kiseki-flash` (flash slice 1: probe-rs; plan, identity locks, state check by reads only, the probe bound to the board by the chip UID, `probe-rs download --verify` and `reset`, build-hash check after; simulator only): `docs/firmware-flash-proposal.md` section 11. Slice 2 adds the Katapult method (the board reset into Katapult, matched by its USB port path, written and read back over the serial node; or a Katapult already running, named by `--port`); slice 3 the `rp2040-rom` method for RP2040 boards (the firmware's reboot request, or a board in BOOTSEL named by `--usb-path`; PICOBOOT over USB bulk through `nusb`, erase and write per sector, read-back of every page, REBOOT; the fallback `--uf2-dir` for a drive the user mounted; the udev rule `docs/user/examples/60-kiseki-rp2040.rules`). A board whose identity cannot be checked (named by `--usb-path` or `--uf2-dir`, or on a probe that cannot read the chip UID) needs the confirmation of the unchecked-identity rule. All of it runs on the simulator and fakes only; real runs are hardware tests 231 to 235 (`docs/hardware-test-queue.md`).
