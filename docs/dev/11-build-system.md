# 11. Build system

The host crates build with plain Cargo. This chapter is about the firmware
build: how one crate becomes an image for a particular board, what the
options are, and what it takes to add a board or a chip.

The normal way to build is `cargo fw` from the repository root,
described [below](#the-firmware-build-tool). The cargo aliases in `fw/`
give the same images and are convenient during firmware development.

Every command and option is documented in
[`fw/README.md`](../../fw/README.md) and in the user guide's
[Building firmware](../user/04-building-firmware.md). This chapter
explains the mechanism.

## Two workspaces

The repository root is the host workspace. `fw/` is a separate workspace
with its own lock file, target directory and `.cargo/config.toml`. It
builds for a different target with a size-tuned profile, and must not be
pulled into `cargo test --workspace`.

`fw/.cargo/config.toml` sets only the default target
(`thumbv6m-none-eabi`), the rustc wrapper and `DEFMT_LOG`, for
rust-analyzer and `fw/step-time-bench`. It has no aliases and no runners,
and the firmware crates have no default features (user decision
2026-12-08): every image is built with `cargo fw` from the top
directory, which picks the crate, target, chip feature and profile from the
board's `mcu` (`kiseki_board::build_target`):

| family | target | chip feature | profile |
|---|---|---|---|
| STM32G0B1 | `thumbv6m-none-eabi` | `stm32g0b1re` (every G0B1 package: one die) | `release`, or `release-small` at 128 KiB flash or less |
| STM32H723, STM32H750 | `thumbv7em-none-eabihf` | `stm32h723ze`, `stm32h750vb` | `release` |
| STM32F103 (the Sovol Zero toolhead, an F103xB: 128 KiB, 20 KiB RAM; K-549) | `thumbv7m-none-eabi` | `stm32f103cb` | `release-small` at 128 KiB flash or less, else `release` |
| RP2040 (the Eddy USB) | `thumbv6m-none-eabi`, crate `kiseki-fw-rp` | `rp2040` | `release`; the UF2 file is made by `ks-uf2` |

The tool (`ks-fw`, `cargo fw` in a checkout) has one subcommand per job,
each taking only its own flags (clap subcommands sharing the INPUT, mode
and build flags; user decision 2026-12-14): `build`, `plan` (resolve and
print, build nothing), `clippy` (clippy on the same image), `flash`,
`debug-run` (under a debug probe: `probe-rs run`, after the flash step's
checks) and `options-file PATH`; the help lists `build` and
`flash` only, the others are hidden developer commands, and the former
names `print` and `run` are refused with the new one (K-762). `flash` and `debug-run` take `--dry-run`
(print the build and flash plans), `--elf FILE` and `--force-rebuild`. The F1 target needs
`rustup target add thumbv7m-none-eabi`.

The Rust target and the chip feature have to be chosen before `build.rs`
runs, so Cargo cannot derive them from the board file. `build.rs` checks
them against the board file and fails naming `cargo fw` when they do
not fit. A bare `cargo build` in `fw/` fails at once: the HAL is an
optional dependency switched on by the chip feature, so without one only
the build script's host dependencies compile, and the build script's first
statement finds no options file.

## From board file to image

```mermaid
flowchart TB
    BF["configs/boards/id.board.kdl"]:::host --> KB["kiseki-board:<br/>load, validate, resolve"]:::host
    TOOL["cargo fw build:<br/>options file"]:::host --> ENV
    ENV["KISEKI_FW_BUILD_OPTIONS<br/>(the options file)"]:::host --> KB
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

1. **Read the options file** (`BuildOptions::from_process_env`, the first
   statement): no file, or a former `KISEKI_*` option variable set, stops
   the build naming `cargo fw`.
2. **Load the board file** named by `board` (required) with `kiseki_board::Board::load`. A board marked `simulated #true`
   is refused.
2. **Resolve the device instance** (`Board::resolve` with `DeviceChoices`):
   one firmware image is built for one link, one bootloader layout and one
   flash size, taken from the board file unless `link`,
   `bootloader` or `flash-kib` override them.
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
   `link_can`, `eddy_probe_bus`, the driver transports the driver table
   uses (`drivers`, `driver_uart`, `driver_lines`, `driver_spi`,
   `driver_spi_hw`), `driver_bus_wiring`,
   `tick_in_ram`, `small_flash`.
7. **Generate the linker scripts**: `memory.x` (flash origin after the
   bootloader, RAM, and for Katapult builds a region for the bootloader
   request word in the last 8 bytes of RAM), `size_budget.x` (the size
   assertion), and the section that places the tick's code in RAM.

`src/main.rs` includes the generated file as `mod board`. Board differences
are therefore data: no board has its own source file.

**The build hash.** The hash that an image reports when it identifies
itself has two halves (`kiseki_board::build_word`). The upper 32 bits are
a decoded word: the CPU, the flash size (RP2040: the boot2), the
bootloader offset, an 8-bit hash of the board id and the link kind, from
tables. The lower 32 bits hash three things:

* the board file's hash,
* the name of the chosen link, because the input table and other indices
  depend on both,
* the build options that shape the image (`BuildOptions::build_hash`).

The host refuses any difference at startup; the flash step refuses a
change of the word, and a running image whose hash it cannot decode
(one from before the split), unless a flag allows it (a config-hash
change is a note). 
The host computes the same value from the printer config, using the same
function that the build tool derives its options with. An image built with
other options than the config asks for is therefore refused at connect.

The image also stores the hash as the static `IMAGE_BUILD_HASH`.
`cargo fw flash --elf` reads it from the ELF's symbol table to
check a prebuilt image against the config before flashing.

`ks-device board check FILE` prints the board hash and, for each link,
the build hash before options.

## Build options

`build.rs` reads the options through `kiseki_board::build_options`. They
come from an options file named by `KISEKI_FW_BUILD_OPTIONS`, which is
what `cargo fw` writes; the former per-option environment variables are
not read (K-775). The names below are the options file's nodes.
`fw/README.md` describes each with its values.

| option | selects |
|---|---|
| `board` | the board file (an id or a path) |
| `link` | `usb` or `can`; one link per image |
| `bootloader` | `none` or `<kind>@<offset>` |
| `flash-kib` | total flash size |
| `can-bitrate` | CAN bit rate; bit timing is derived at build time (`kiseki_fw_support::can_timing`) and must be exact |
| `device-id` | a fixed device id instead of one derived from the chip's unique id |
| `status-pin` | status LED pin |
| `spare-pins` | header pins exposed to the host as toggle pins |
| `unused-motors` | steppers kept as inert slots. `cargo fw` adds every motor no config stepper uses (not in board mode) |
| `socket-modules` | the register-bus modules in board sockets, `<socket>=<kind>[@<address>]` in board motor order (`M1=tmc2209,M3=tmc5160,M5=tmc2209@1`). From the steppers' `driver` modules, or board mode's `firmware { socket-modules }`. With the board file it gives the per-motor driver table, `tables::driver_table`, rendered as `board::DRIVER` and `board::DRIVER_ROUTE`; the firmware does not read them yet |
| `i2c-bus` | the I2C bus (the eddy probe's): a board `i2c-bus` name or `<scl>,<sda>`; unset: no bus. `cargo fw` derives it from the config's `i2c-bus` declaration; the bus clock and pull-ups are set at run time (was `KISEKI_EDDY_PROBE` until 2026-12-08) |
| `spi-bus` | the SPI bus: any board `spi-bus` name, or `<sck>,<miso>,<mosi>` for the driver bus's wires bit-banged; unset: no bus. From the config's `spi-bus` declaration |
| `accelerometer` | the board accelerometer to read (EBB36 `ADXL345`, Sovol Zero toolhead `LIS2DW`; STM32G0 and STM32F103 only): builds the task for its chip (the resource's `kind=`: ADXL345 or LIS2DW12); its bus must be in `spi-bus`. From the config's `accelerometer` node |
| `step-output` | `burst` (default) or `precise-interrupt` (G0, experimental; [chapter 6](06-step-output-and-drivers.md)) |
| `step-mirror` | analyser mirror pins (marker, STEP and DIR mirrors, per motor on its own STEP or DIR port): from the config's `stepper-mirror` node in any image, or `--set` for a bench image; a bench term of the build hash either way, which the host expects when the config derives it ([config.md](../config.md) "Analyser mirror pins") |
| `hardware-pwm` | `on` (default: hardware PWM where the pin has a timer channel) or `off` (software PWM on every output) |
| `neopixel` | the board's addressable-LED chain on or off |
| `log` | defmt logging `on` or `off`; the default is off with 128 KiB of flash or less and on above. `DEFMT_LOG` must match, which the build checks |
| `test-pwm-outputs`, `test-neopixel`, `boot-marker` | bench pins: test PWM outputs, a test LED chain, a boot-stage marker |
| `steps-per-tick-limit` | the advertised steps per tick (1..=25), bench images only, every step output (was `burst-limit`) |
| `allow-placeholder` | build from a board file with placeholders (test images only) |
| `watchdog` | independent watchdog on or off |
| `heat-without-watchdog` | allow heating in an image without a watchdog |
| `tick-in-ram` | run the motion tick from SRAM or flash |
| `opt-level` | the optimisation level an experiment expects |
| `size-budget-pct` | the size budget, for an experiment |

Cargo features of the firmware crate select a chip (`stm32g0b1re`,
`stm32g0b1rc`, `stm32g0b1cb`, `stm32h723ze`; exactly one), measurement images
(`bench-stream`, `bench-lean`, `tick-profile`) and hardware-test images that
inject one failure each (`panic-test`, `watchdog-test`, `slow-tick-test`,
`refused-tick-test`, `boot-*-test`, `log-flood-test`, and on the STM32F103
`stack-overflow-test`, `stack-overflow-large-test`).

## Profiles and optimisation level

| profile | level | used for |
|---|---|---|
| `release` | 2 (speed), fat LTO, one codegen unit | boards with more than 128 KiB flash |
| `release-small` | `s` (size) for the firmware and its dependencies; `kiseki-motion-eval` stays at 2 | boards with 128 KiB or less (EBB36) |

`build.rs` reads the level that Cargo built with and fails if it does not
fit the board's flash size.

Under fat LTO, a per-package level holds only for non-generic code.
`kiseki-fw-core` is generic over the HAL, so it is compiled at the
firmware crate's level, the motion tick included. The small profile's tick
is therefore slower and is measured separately ("Optimisation level per
board" in `fw/README.md`).

On 128 KiB boards the device state lives in a zero-initialised static
(`small_flash`), which keeps its initial image out of flash.

## Size budget

The link fails when an image uses more than 85 % of its flash region
(`SIZE_BUDGET_PCT`, an `ASSERT` in the generated `size_budget.x`). Growth
is then noticed when it happens, not when the image stops fitting.

Exceptions are listed in `SIZE_BUDGET_EXCEPTIONS`, each with a bean that
tracks it. There is one today: the EBB36 image with the eddy probe has no
budget.

## Tick in RAM

`mcu { tick-in-ram #true|#false }` in the board file, or `tick-in-ram`
for one build; default on for the STM32G0, off and unsupported for the H723.

`build.rs` (`ramtext_sections`) generates an output section whose run
address is the start of RAM and whose load image is in flash, right after
the vector table. The functions are named by their mangled symbol paths
(`RAMTEXT_FUNCTIONS`). Each has a linker `ASSERT` that it matched, so a
rename, or a function that the compiler inlined away, fails the link
instead of silently running from flash. No source attribute is needed.
`ramtext::init` copies and verifies the code at boot
([chapter 5](05-firmware-architecture.md)).

## Chip families

Everything chip-specific sits behind the items listed in
[`src/chip/mod.rs`](../../fw/kiseki-fw-stm32/src/chip/mod.rs): the clock
tree and its crystal-free fallback, the GPIO blocks for the early safe
levels, the watchdog, the reset cause, the USB driver, the thermistor ADC,
the checks before and after init, and the interrupt priorities.

| family | file | chips | target | notes |
|---|---|---|---|---|
| `g0` | `chip/g0.rs` | STM32G0B1 (RE, RC, CB packages are one die) | `thumbv6m-none-eabi` | 64 MHz, device tick 8 MHz, USB from HSI48, FDCAN |
| `h7` | `chip/h7.rs` | STM32H723 | `thumbv7em-none-eabihf` | 400 MHz, device tick 8 MHz, USB only; no CAN, no probe bus, no LED driver yet; STEP on several GPIO ports |
| `f1` | `chip/f1.rs` | STM32F103 (built as the CB: 128 KiB, 20 KiB RAM, Katapult's request slot at its end, 0x2000_4FF8) | `thumbv7m-none-eabi` | 72 MHz from the crystal (one is required), device tick 8 MHz from TIM2 cascaded into TIM3 (no 32-bit timer), CAN through the bxCAN or a USB link (CDC-ACM, ksk-pirk; one per image: USB and CAN share the packet SRAM; no USB on the 64 MHz fallback tree), JTAG pins released (SWD kept), hardware SPI on its own pin table (ksk-nadl), software PWM only, no driver bus, probe bus or LED driver yet; never run on hardware (ksk-ve3r) |
| (own crate) | `fw/kiseki-fw-rp` | RP2040 | `thumbv6m-none-eabi` | device tick 1 MHz, probe-only (no motors), USB; [`docs/rp2040.md`](../rp2040.md) |

Board files for the Octopus V1.1 with F407, F429 and F446 chips exist in
`configs/boards/`, but the firmware has no F4 chip family, so they cannot
be built.

## Adding a board

For a board with a supported chip no code changes:

1. Write `configs/boards/<id>.board.kdl` (format:
   [`docs/board-definition.md`](../board-definition.md)); `based-on` can
   derive it from an existing file. Check it with
   `ks-device board check configs/boards/<id>.board.kdl`.
2. Build with `cargo fw build --board <id>`.
3. Add a `cargo fw plan` line to `scripts/check-fw-config.sh`, the image to
   `scripts/check-fw.sh` (normal set if it is the board's most complete
   image, otherwise the full set), and the board to `fw/README.md`.
4. Add entries to the hardware test queue for the board's first power-up.

The build enforces these constraints today:

* A G0 or F1 board must have all STEP pins on one GPIO port. The H723
  allows several. The F1 uses the G0's step-slot cost model (unmeasured
  on the F103).
* At most four heaters, four PWM outputs and four ADC channels are exposed
  on the wire (`THERMAL_WIRE_MAX`).
* A `uart` link fails the build.

## Adding a chip family

1. `kiseki_fw_support::chip`: the family, its target, RAM and GPIO ports.
2. A Cargo feature for the chip and aliases in `fw/.cargo/config.toml`.
3. `src/chip/<family>.rs` providing the items of `chip/mod.rs`.
4. A step-slot cost model in `kiseki_fw_support::step` for the step limit.
5. Verify the interrupt priority scheme on the new core
   (`kiseki_fw_support::irq_prio`).

Another vendor's chips get their own firmware crate beside
`kiseki-fw-stm32`, reusing `kiseki-fw-core` and `kiseki-fw-support`, as
`kiseki-fw-rp` does for the RP2040. `kiseki_board::build_target` maps each
chip to its crate, target, feature and profile.

A dual-core chip must not enable the `single-core` feature of
`kiseki-fw-support`: `IrqCell` is sound only on one core.

## The firmware build tool

Code: [`crates/kiseki-fwbuild`](../../crates/kiseki-fwbuild/src/main.rs).

`cargo fw` is an alias for running `ks-fw`. It has two
modes:

* **Printer-config mode**, `cargo fw build --config <printer.kdl> --device <name>`.
  The options are derived from that device in the config, including its
  `firmware { }` node, and the link's `id=` is built in as the device id.
  Only the firmware-relevant part of the config is read.
* **Board mode**, `cargo fw build --board <board> [--config-node KDL]...`.
  The tool makes a printer config in memory, with one device `main` on the
  board's first link, adds the `--config-node` layers, and then derives
  the options exactly as in printer-config mode.

In both modes the tool writes an options file, passes it as
`KISEKI_FW_BUILD_OPTIONS`, and runs cargo inside `fw/` with the crate,
target, chip feature and profile from `kiseki_board::build_target`. For
the RP2040 it also writes a UF2 file. `plan` resolves and prints
without building. The images are byte-identical to those of the direct
commands in `fw/`. Cargo builds in its own target directory (`fw/target`,
or `CARGO_TARGET_DIR` / `build.target-dir`); a release package's `ks-fw`
whose cargo names none builds in `fw-target/` of the data directory
(`$KISEKI_DATA`, `kiseki_config::data_dir`) and saves its images in
`firmware-builds/` there (`fw/README.md`, "Saved builds"). Outside the
tree the build output's path is not remapped, so a package's images
can depend on that path (K-145).

The derivation of options from a config is in `kiseki-config`
(`firmware_options`). The host uses the same function at connect to
compute the build hash it expects.

A board file can declare a probe as part of the board, as the Eddy USB's
file does (`eddy-probe "LDC" bus="LDC-I2C"`). Board mode compiles it in,
and a printer config declares the bus (`i2c-bus "ldc-i2c"
from="eddy:LDC-I2C"`) and refers to the probe with `eddy-probe ...
from="eddy:LDC" bus="ldc-i2c"`.

### Flashing (`flash`)

Code: [`crates/kiseki-flash`](../../crates/kiseki-flash/src/lib.rs).
Guide: [`docs/user/05-flashing.md`](../user/05-flashing.md).

`flash` hands the built image to `kiseki-flash`, a library whose only
contact with the system is its `Env` trait. That is what lets the flows
run in tests against simulated bootloaders. The flow is the same for every
method:

1. **Plan.** The method follows from the board's bootloader and link, or
   from `--flash-method`. The board is found by its device id, then by a
   `previous-id`, or on a port given by hand.
2. **Check safety before the reset.** The tool holds the device locks for
   the whole run and only reads from the board. It refuses if another host
   owns the board, if the board is moving, heating or holding a driver
   (unless `--force-release`), or if its state cannot be read (unless
   confirmed).
3. **Write and verify**, by the method below.
4. **Check the come-back.** The flash succeeds only when the board answers
   under its id with the build hash of this run.

The methods:

| method | how it writes |
|---|---|
| `probe-rs` | Requires exactly one debug probe. Checks that the probe is wired to the right board by comparing the chip UID read through it with the board's `uid_hash`. Then `download --verify` and `reset`. |
| `katapult` on USB | Resets the board into Katapult and accepts only the Katapult device on the same USB port path. Kiseki's own Katapult client (`katapult/`) writes each block and reads it back. A board's own USB serial port (`cdc_acm`, `usb::tty_driver`) that answers neither Identify nor as Katapult (other firmware on a `--port`, or a hung Kiseki image found by its id) gets the 1200-baud touch directly, its state unknown and its identity unchecked (`confirm::decide`, `--port` with `--yes`) (`Pre::no_identify`, `katflow.rs`; K-929). |
| `katapult` on CAN | Finds the board by Kiseki discovery and reads its `uid_hash`, whose low 6 bytes are the Katapult CAN UUID. After the bootloader request it waits for that UUID and runs the same Katapult session over CAN (`canflow.rs`, `katapult/can.rs`). A board named by `--katapult-uuid` that answers the Katapult query as Klipper (assumed, not verified: no Klipper host holds it) is first sent Klipper's reboot request `[0x02, uuid]` (K-925; simulated node `CanOther` in `katapult/cansim.rs`). |
| `rp2040-rom` | Sends the firmware's reboot request and accepts only the ROM boot device on the same USB port path. Speaks PICOBOOT (`picoboot/`): erase and write per sector, with every page read back, then reboot. |

A board whose identity cannot be checked first, such as one already in its
bootloader, needs an explicit confirmation.

## Invariants

| invariant | why |
|---|---|
| a firmware image is built from exactly one board file and one device instance | the device build hash identifies the pin and input numbering both sides use |
| target, chip feature and optimisation level are checked against the board file | a wrong combination must fail at build time with the right command |
| the size assertion is part of the link | an image that is too large must not be produced at all |
| every function placed in RAM is asserted to exist | a silent fall back to flash would hide a regression |
| boards differ only in generated data | no per-board code paths to keep in step |
| the host's expected build hash and the tool's options come from one function (`firmware_options`) | a config and the image built for it cannot disagree silently |
| a flash succeeds only when the board comes back with this run's build hash | a write that did not take is never reported as done |
