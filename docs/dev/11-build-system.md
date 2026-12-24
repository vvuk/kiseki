# 11. Build system

The host crates build with plain Cargo. The firmware does not: one
firmware crate serves every board, and what an image contains depends on
the board file and on the printer config that will drive it. This
chapter explains how those two files become a firmware image, how the
image is identified so that the host and the flash tool can tell whether
it is the right one, how the build and flash tool works, and what it
takes to add a board or a chip.

Read [chapter 5](05-firmware-architecture.md) first, and know the board
file and printer config formats ([`docs/board-definition.md`](../board-definition.md),
[`docs/config.md`](../config.md)). How to build and flash as a user is in
the user guide, [Building firmware](../user/04-building-firmware.md) and
[Flashing](../user/05-flashing.md). Every command, option and image is
documented in full in [`fw/README.md`](../../fw/README.md).

## From files to image

```mermaid
flowchart TB
    CFG["printer config<br/>(one device)"]:::host --> DER
    BF["board file<br/>configs/boards/id.board.kdl"]:::host --> DER
    DER["ks-fw: derive the options<br/>kiseki_config::firmware_options"]:::host --> OPT
    OPT["options file<br/>KISEKI_FW_BUILD_OPTIONS"]:::host --> CARGO
    DER --> CARGO["cargo in fw/:<br/>crate, target, chip feature, profile<br/>from kiseki_board::build_target"]:::host
    CARGO --> BR["build.rs: load the board,<br/>resolve the device, check"]:::device
    BR --> GEN["board.rs, memory.x,<br/>cfg flags"]:::device
    GEN --> ELF["linked ELF"]:::device
    ELF --> STAMP["ks-fw: stamp the image id,<br/>make the UF2 (RP2040)"]:::host
    STAMP --> OUT["image: --out, saved,<br/>or flashed"]:::host
```

The path has two halves. The *build tool*, `ks-fw`, runs on the host. It
reads the printer config and the board file, derives the firmware's
*build options*, writes them to an options file, and runs Cargo in `fw/`
with the right crate, target, chip feature and profile. Cargo runs the
firmware crate's build script, `build.rs`, which reads the options file,
loads the same board file, and generates the code and linker scripts that
make this image fit this board. After the link, the build tool writes the
image id into the ELF and, for the RP2040, makes a UF2 file.

The rest of this chapter follows that path.

## Two workspaces

The repository root is the host workspace. `fw/` is a separate workspace
with its own lock file, target directory and `.cargo/config.toml`. It
builds for other targets with profiles tuned for size, and must stay out
of `cargo test --workspace`.

`fw/.cargo/config.toml` sets only a default target
(`thumbv6m-none-eabi`), the rustc wrapper and `DEFMT_LOG`, for
rust-analyzer and `fw/step-time-bench`. It has no aliases and no runners,
and the firmware crates have no default features. Every image is built
with `cargo fw` from the repository root.

The rustc wrapper, `fw/rustc-remap.sh`, remaps the paths of the tree and
of the Cargo registry. Panic locations embed source paths, so without it
the image's size, and its margin under the size budget, would change with
the checkout path.

A bare `cargo build` in `fw/` fails at once. The HAL is an optional
dependency switched on by the chip feature, so without one only the build
script's own dependencies compile, and the build script's first statement
finds no options file:

```text
no build options: firmware images are built with `cargo fw` (fw/README.md); a bare `cargo build` in fw/ builds nothing
```

## The build tool

Code: [`crates/kiseki-fwbuild`](../../crates/kiseki-fwbuild/src/lib.rs).

`ks-fw` is the build and flash tool. In a checkout, `cargo fw` runs it;
the alias in the root `.cargo/config.toml` is `run -q -p kiseki-fwbuild --`,
so there is nothing to install. A release package ships it as a program.

### Modes

The tool has three ways of saying what to build. All three end in the
same derivation of options from a printer config.

* **Printer-config mode**, `--config <printer.kdl> --device <name>`. The
  options are derived from that device of the config, including its
  `firmware { }` node, and the link's `id=` is built in as the device id.
  Only the parts of the config that concern the firmware are read, so a
  config with placeholders elsewhere still builds. Without `--device`,
  `build`, `plan`, `clippy` and `flash` cover every device of the config.
  Without `--config`, the tool looks for the config as `ks-printer` does:
  `$KISEKI_CONFIG`, then `$XDG_CONFIG_HOME/kiseki/printer.kdl`.
* **Board mode**, `--board <board> [--config-node KDL]...`. The tool makes
  a printer config in memory with one device, `main`, on the board's first
  link, merges each `--config-node` into it as an included file would be
  merged, and then derives the options exactly as in printer-config mode.
  `cargo fw plan` shows the config it made.
* **Test-config mode**, `--test-config <file>`. A *test config* is a file
  in `fw/test-configs/` that describes one image (see
  [Test configs](#test-configs)). The tool turns it into the equivalent
  board-mode or printer-config command and runs that.

The derivation lives in `kiseki-config`, in the module
`kiseki_config::firmware_options` (`derive`). The host uses the same
module at connect (`expected_build`) to compute the build hash it
expects, so a config and an image built for it cannot disagree without
the host noticing.

A board file can declare a probe as part of the board, as the Eddy USB's
file does (`eddy-probe "LDC" bus="LDC-I2C-BUS"`). Board mode builds it in. A
printer config declares the bus (`i2c-bus "ldc-i2c" from="eddy:LDC-I2C-BUS"`)
and refers to the probe with `eddy-probe ... from="eddy:LDC" bus="ldc-i2c"`.

### Subcommands

Each subcommand takes the mode flags above, `--features` for extra cargo
features, `--set KEY=VALUE` for the bench options, and only its own flags
besides. `cargo fw --help` lists the ones a user needs; the others are
hidden developer commands.

| subcommand | what it does |
|---|---|
| `build` | builds the image; `--out DIR` copies it out |
| `flash` | builds the image (or takes `--elf FILE`, or a saved image), writes it to the board and checks that the board comes back with it ([Flashing](#flashing)) |
| `build-request`, `import`, `remote-builder` | build on another machine ([below](#images-built-on-another-machine)) |
| `source-id` | prints the firmware source id |
| `plan` (hidden) | resolves everything and prints the options, the build hash and the cargo command; builds nothing |
| `clippy` (hidden) | runs clippy on the same image |
| `debug-run` (hidden) | runs the flash step's checks, then `probe-rs run`, which writes the image and streams its defmt log |
| `options-file PATH` (hidden) | writes the options file and prints the cargo flags that build with it, for rust-analyzer |

`flash` and `debug-run` take `--dry-run`, which prints the build and
flash plans, and `--force-rebuild`, which builds even when a saved image
matches. The old names `print` and `run` are refused with their new
names.

### What a build run does

The planning is a pure function, `kiseki_fwbuild::plan::plan`, tested
without running Cargo. It loads the board, refuses a board file marked
`simulated #true`, and takes the crate, target, chip feature and profile
from `kiseki_board::build_target`. Then `kiseki_fwbuild::run`:

1. writes the options file to
   `<target dir>/kiseki-build/options-<hash of the text>.kdl`, only when
   the text changed, so that an unchanged build is not rebuilt;
2. runs Cargo in `fw/` with `KISEKI_FW_BUILD_OPTIONS` naming that file.
   It first removes from Cargo's environment every variable that shapes a
   build (`RUSTFLAGS`, `RUSTC_WRAPPER`, `CARGO_PROFILE_*`,
   `CARGO_TARGET_<triple>_*` and others) and the variables of the outer
   `cargo run`, so that `fw/.cargo/config.toml` is the only source of
   flags. It says so in one line when it removed any;
3. stamps the image id into the ELF (`run::stamp`);
4. on the STM32F103, runs the stack frame check
   (`fw/check-stack-frames.sh`), and fails the build if it fails;
5. for the RP2040, writes the UF2 file beside the ELF with `kiseki-uf2`;
6. prints the ELF's path and copies the image to `--out`.

The target directory is the one Cargo reports: `fw/target`, or
`CARGO_TARGET_DIR`, or `build.target-dir`. A release package whose Cargo
names none builds in `fw-target/` of the data directory
(`kiseki_config::data_dir`). The rustc wrapper remaps only the tree and
the Cargo home, not that directory, so a package's images can depend on
where it is.

Two `cargo fw` runs for the same crate and profile must not run at the
same time. Cargo serialises the compile, but the ELF is copied after
Cargo returns, and the other build may have replaced it by then.

**Which tree.** The tool builds the `fw/` and reads the `configs/boards/`
of one tree (`plan::tree_root`). When the directory above its own binary
holds `fw/Cargo.toml` and `configs/`, as in a release package, that is the
tree. Otherwise it is the checkout the tool was compiled in. In a deploy
tree (`docs/config.md`, "Board and include search") there is nothing to
build: `flash` offers the deploy's own image, `backup` and `restore` use its
`configs/`, and every command that needs the source is refused.

## Build options

`build.rs` reads every option through
`kiseki_board::build_options::BuildOptions`, from the options file that
`KISEKI_FW_BUILD_OPTIONS` names. The file is KDL, one node per option:

```kdl
board "btt-ebb36-v1.2"
i2c-bus "I2C.3,I2C.4"
flash-kib 128
```

The parser is strict: an unknown option, a duplicate, or a missing or
extra argument is an error with its line and column. A relative path in
the variable is resolved against `fw/`. No other environment variable is
read as an option.

The options fall into four groups. `fw/README.md`, "Build", gives each
with its config node, default and values.

| group | options |
|---|---|
| the device instance | `board`, `link` (`usb`, `can` or `uart`; one link per image), `bootloader` (`none` or `<kind>@<offset>`), `flash-kib`, `can-bitrate`, `uart-baud`, `can-bridge`, `device-id`, `device-id-suffix` |
| what the image drives | `i2c-bus`, `spi-bus`, `accelerometer`, `socket-modules`, `comm-pin-idle`, `unused-motors`, `motor-groups`, `spare-pins`, `status-pin`, `neopixel`, `hardware-pwm` |
| how it runs | `step-output` (`burst`, `precise-ring`, `precise-dma`), `tick-in-ram`, `watchdog`, `heat-without-watchdog`, `log` |
| bench and test images only, set with `--set` | `test-pwm-outputs`, `test-neopixel`, `boot-marker`, `step-mirror`, `steps-per-tick-limit`, `motors-only`, `allow-placeholder`, `opt-level`, `size-budget-pct` |

A few rules are worth knowing when you add or change an option:

* `cargo fw` adds to `unused-motors` every motor that no stepper of the
  config uses (not in board mode).
* `can-bitrate` must be met exactly by the CAN bit timing derived at build
  time (`kiseki_fw_support::can_timing`), or the build fails.
* `uart-baud` must be met within 1 % by the UART link's USART clock
  (`kiseki_fw_support::uart_link::check_baud`), or the build fails.
* `log` defaults to off on boards with 128 KiB of flash or less and on
  above. `DEFMT_LOG` must match, and the build checks it.
* `socket-modules` gives, with the board file, the per-motor driver table
  (`kiseki_fw_support::tables::driver_table`).

Cargo features of the firmware crate select the chip (exactly one of
`stm32g0b1re`, `stm32g0b1rc`, `stm32g0b1cb`, `stm32h723ze`, `stm32h750vb`,
`stm32h743vi`, `stm32f103cb`; `rp2040` in `kiseki-fw-rp`), measurement images
(`bench-stream`, `bench-lean`, `bench-step-events`, `tick-profile`;
see [chapter 10](10-simulator-and-tests.md)) and hardware-test images
that each inject one failure (`panic-test`, `watchdog-test`,
`slow-tick-test`, `refused-tick-test`, the `boot-*-test` features,
`log-flood-test`, `stack-overflow-test` and others). Any feature beyond
the chip's changes the build hash, so a printer config never accepts such
an image as its own.

## What build.rs does

[`fw/kiseki-fw-stm32/build.rs`](../../fw/kiseki-fw-stm32/build.rs) `main`
works in this order:

1. **Read the options file** (`BuildOptions::from_process_env`, the first
   statement). With no file, the build stops with the message above.
2. **Load the board file** named by `board`, with
   `kiseki_board::Board::load`. A board marked `simulated #true` is
   refused.
3. **Resolve the device instance** (`Board::resolve` with the
   `DeviceChoices` that `kiseki_board::build_options::device_choices`
   reads from the options). An image is built for one link, one
   bootloader layout and one flash size. They come from the board file
   unless `link`, `bootloader` or `flash-kib` override them. The build
   tool resolves with the same function, so both compute the same build
   hash.
4. **Pick the chip family** from the board's `mcu`
   (`kiseki_fw_support::chip::Family::of_chip`), and check that the Rust
   target and the enabled chip feature fit it. Both were chosen before the
   script ran; a mismatch only happens when someone runs Cargo by hand, and
   the error names `cargo fw`.
5. **Check the optimisation level** against the flash size
   (`check_opt_level`).
6. **Generate the linker scripts**: `memory.x` (flash after the
   bootloader, RAM, the stack layout, and for Katapult builds a region
   for the bootloader request word in the last 8 bytes of RAM),
   `size_budget.x` (the size assertion), and the sections that place the
   tick's code in RAM.
7. **Generate `board.rs`** into `OUT_DIR`: constants (`BOARD_ID`,
   `BOARD_HASH`, which is the image's build hash, `MOTOR_COUNT`,
   `MAX_STEPS_PER_TICK`, `SAFE_LEVELS`, and many more) and macros that
   expand to this board's pin objects (`motor_pins!`, `inputs!`,
   `hold_power_outputs!`, `usb_parts!`, and others). The mapping from
   board resources to code is in `kiseki_fw_support::tables` (feature
   `build`), which is tested on the host.
8. **Emit `cfg` flags** that select code: `chip_family` and `h7_part`,
   `link_usb` or `link_can`, `can_bxcan`, `can_bridge`, the step output
   (`step_precise_ring`, `step_precise_dma`),
   the driver transports (`drivers`, `driver_uart`, `driver_lines`,
   `driver_spi`, `driver_spi_hw`), `eddy_probe_bus`, `accelerometer`,
   `neopixel`, `motor_groups`, `tick_in_ram`, `small_flash`,
   `stack_below_statics`, and others.

`src/main.rs` includes the generated file as `mod board`. Differences
between boards are therefore data: no board has a source file of its own.

`fw/kiseki-fw-rp/build.rs` is the RP2040's counterpart. It reads the same
options through the same type, loads the board file, and generates its
own `memory.x`, `size_budget.x` and `board.rs`.

## Identifying an image

Two numbers identify a firmware image: the build hash says what it was
built *for*, the image id says *which bytes* it is.

### The build hash

The *build hash* is a 64-bit value that an image reports when it
identifies itself. The firmware stores it as the static
`IMAGE_BUILD_HASH`. It has two halves (`kiseki_board::build_word`).

The upper 32 bits are the *must-match word*, decoded from fixed tables:

| bits | field |
|---|---|
| 31-26 | reserved, 0 |
| 25-18 | an 8-bit hash of the board id |
| 17-10 | the CPU |
| 9-6 | the flash size (STM32) or the boot2 setup (RP2040) |
| 5-2 | the bootloader offset |
| 1-0 | the link kind |

The codes in these tables are never reused, so an image built today
decodes the same way later.

The lower 32 bits are the *config hash*. It hashes everything else that
shapes the image: the board file's hash, the name of the chosen link
(the input table and other indices depend on both), the build options
that shape the image, the cargo features beyond the chip's, and a term
for each bench option that changes the image
(`BuildOptions::image_build_hash`). The device id is not part of it.

The build hash is checked in three places:

* **At connect**, the host computes the hash it expects from the printer
  config and refuses a device that reports another. An image built with
  other options than the config asks for is therefore refused.
  `ks-printer --allow-firmware-mismatch` overrides this, with a warning.
* **Before flashing a prebuilt image**, `cargo fw flash --elf` reads
  `IMAGE_BUILD_HASH` from the ELF's symbol table and checks it against
  the config.
* **Before writing**, the flash step compares the new image's must-match
  word with the running image's. A different word means another CPU, flash
  size, bootloader offset or board, and is refused unless
  `--force-firmware-change` is given; a change of link kind alone needs
  `--allow-link-change`. A change of the config hash only is reported.

`ks-device board check FILE` prints a board file's hash and, for each
link, the build hash before options.

### The image id

The *image id* (`kiseki_proto::ImageId`) is 32 bits of a hash of the
image's loadable bytes, every `PT_LOAD` segment of the ELF with its
address, with the id's own four bytes taken as zero. `ks-fw` computes it
after the link and writes it into the image's `IMAGE_ID` static
(`kiseki_flash::image::stamp_image_id`), before the UF2 and every copy
are made. The firmware reports it when it identifies itself, and the
flash step's come-back check compares it with the ELF's.

Two values mean "not known": 0 (`ImageId::NONE`, firmware too old to
report it, or a simulated device) and `0xffffffff`
(`ImageId::UNSTAMPED`, an image linked by Cargo without `ks-fw`).

Because the paths in the image are remapped, two images of the same
source, toolchain and options built in the same directory are
byte-identical and have the same id.

## Chips, profiles and memory

### The chip table

`kiseki_board::build_target` maps a board file's `mcu` to what builds it:

| chip | crate | target | chip feature | profile |
|---|---|---|---|---|
| STM32G0B1RE, RC | `kiseki-fw-stm32` | `thumbv6m-none-eabi` | `stm32g0b1re` | `release`, or `release-small` at 128 KiB of flash or less |
| STM32G0B1CB (EBB36) | `kiseki-fw-stm32` | `thumbv6m-none-eabi` | `stm32g0b1re` | `release-small` |
| STM32H723ZE | `kiseki-fw-stm32` | `thumbv7em-none-eabihf` | `stm32h723ze` | `release` |
| STM32H750VB (Sovol Zero main board) | `kiseki-fw-stm32` | `thumbv7em-none-eabihf` | `stm32h750vb` | `release`, or `release-small` at 128 KiB or less |
| STM32H743VI (no board) | `kiseki-fw-stm32` | `thumbv7em-none-eabihf` | `stm32h743vi` | `release` |
| STM32F103CB (Sovol Zero toolhead) | `kiseki-fw-stm32` | `thumbv7m-none-eabi` | `stm32f103cb` | `release-small` at 128 KiB or less, else `release` |
| RP2040 (BTT Eddy USB) | `kiseki-fw-rp` | `thumbv6m-none-eabi` | `rp2040` | `release` |

Every STM32G0B1 package is one die, so `cargo fw` builds all of them with
`stm32g0b1re` (`BuildTarget::build_feature`). The flash size comes from
the board file. The Sovol Zero's H750 is built as a 1 MiB part, as its
board file's `flash-kib` says. The targets need
`rustup target add thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi`.

### Profiles and optimisation level

| profile | level | used for |
|---|---|---|
| `release` | 2 (speed), fat LTO, one codegen unit | boards with more than 128 KiB of flash |
| `release-small` | `s` (size) for the firmware and its dependencies; `kiseki-motion-eval` stays at 2 | boards with 128 KiB or less |

`build.rs` reads the level Cargo built with and fails if it does not fit
the board's flash size.

Under fat LTO a per-package level holds only for code that is not
generic. `kiseki-fw-core` is generic over the HAL, so it is compiled at
the firmware crate's level, the motion tick included. The small profile's
tick is therefore slower, and is measured separately ("Optimisation
level per board" in `fw/README.md`).

On boards with 128 KiB or less, the device state lives in a
zero-initialised static (`cfg(small_flash)`), which keeps its initial
image out of flash.

### Size budget

The link fails when an image uses more than 85 % of its flash region
(`SIZE_BUDGET_PCT`, an `ASSERT` in the generated `size_budget.x`). Growth
is noticed when it happens, not on the day the image stops fitting.

Some boards have a budget of their own, listed in
`SIZE_BUDGET_EXCEPTIONS` with the reason: every EBB36 image may use 96 %,
every Sovol Zero toolhead image 92 % and every Sovol SV06 ACE toolhead
image 90 %. `--set size-budget-pct=N`
changes the budget for an experiment.

### Tick in RAM

`mcu { tick-in-ram #true|#false }` in the board file, or `tick-in-ram`
for one build, runs the motion tick's code from SRAM. It is on by default
for the STM32G0, and the build refuses it on the other families. It
cannot be combined with the stack below the statics, since both need the
start of RAM.

`build.rs` (`ramtext_sections`) generates an output section whose run
address is the start of RAM and whose load image sits in flash right
after the vector table. The functions are named by their mangled symbol
paths (`RAMTEXT_FUNCTIONS`, and a list per step output). Each has a
linker `ASSERT` that it matched, so a renamed function, or one the
compiler inlined away, fails the link instead of silently running from
flash. No source attribute is needed. `ramtext::init` copies and verifies
the code at boot ([chapter 5](05-firmware-architecture.md)).

### Chip families

Everything chip-specific in `kiseki-fw-stm32` sits behind the items listed
in [`src/chip/mod.rs`](../../fw/kiseki-fw-stm32/src/chip/mod.rs): the
clock tree and its fallback without a crystal, the GPIO blocks for the
early safe levels, the watchdog, the reset cause, the USB driver, the
thermistor ADC, the checks before and after init, and the interrupt
priorities.

| family | file | chips | notes |
|---|---|---|---|
| `g0` | `chip/g0.rs` | STM32G0B1 | 64 MHz, device tick 8 MHz, USB from HSI48, CAN through the FDCAN |
| `h7` | `chip/h7.rs` | STM32H723, STM32H743, STM32H750 (`cfg(h7_part)` selects the differences) | 400 MHz, device tick 8 MHz, USB link (CAN only as a USB-to-CAN bridge), STEP pins on several GPIO ports, stack and motion statics in the DTCM |
| `f1` | `chip/f1.rs` | STM32F103, built as the CB (128 KiB flash, 20 KiB RAM) | 72 MHz from a required crystal; device tick 8 MHz from TIM2 cascaded into TIM3 (no 32-bit timer); CAN through the bxCAN or a USB link, one per image, because both share the packet SRAM; software PWM only; stack below the statics |
| `f4` | `chip/f4.rs` | STM32F407, STM32F446, STM32F429, and the GD32F425 (`cfg(f4_part)` selects the differences) | 144 MHz, device tick 8 MHz; one link per image: USB, a UART, or CAN through the bxCAN (not on the GD32F425); software PWM only |
| own crate | `fw/kiseki-fw-rp` | RP2040 | device tick 1 MHz, probe only (no motors), USB; [`docs/rp2040.md`](../rp2040.md) |

## Adding a board

A board with a supported chip needs no code:

1. Write `configs/boards/<id>.board.kdl`
   ([`docs/board-definition.md`](../board-definition.md)). `based-on` can
   derive it from an existing file. Check it with
   `ks-device board check configs/boards/<id>.board.kdl`.
2. Build it with `cargo fw build --board <id>`.
3. Add a `cargo fw plan --board <id>` line to
   `scripts/check-fw-config.sh`, the board's most complete image as a test
   config in `fw/test-configs/` (variations in `fw/test-configs/full/`),
   and the board to `fw/README.md`.
4. Add hwtest issues for the board's first power-up
   ([`docs/hardware-test-queue.md`](../hardware-test-queue.md)).

The build refuses, among other things:

* a G0 or F1 board whose STEP pins span more than one GPIO port. The H7
  allows several;
* more than four heaters, four PWM outputs or four ADC channels on the
  wire (`THERMAL_WIRE_MAX`);
* a `uart` link;
* a step output the chip family does not have: `precise-ring` is for the
  G0 and H7, `precise-dma` for the H7;
* `step-output "precise-interrupt"`, which is removed (the refusal points
  to `precise-ring`).

## Adding a chip family

1. `kiseki_fw_support::chip`: the family, its target, its RAM and GPIO
   ports.
2. A row in `kiseki_board::build_target::BUILD_TARGETS`, a CPU code in
   `kiseki_board::build_word`, and a Cargo feature for the chip in the
   firmware crate.
3. `src/chip/<family>.rs`, providing the items of `chip/mod.rs`.
4. A step-slot cost model in `kiseki_fw_support::step` for the step
   limit.
5. A check of the interrupt priority scheme on the new core
   (`kiseki_fw_support::irq_prio`).

Another vendor's chips get their own firmware crate beside
`kiseki-fw-stm32`, reusing `kiseki-fw-core` and `kiseki-fw-support`, as
`kiseki-fw-rp` does for the RP2040.

A dual-core chip must not enable the `single-core` feature of
`kiseki-fw-support`: `IrqCell` is sound only on one core.

## Test configs

Every image that a check builds is a *test config*: a file in
`fw/test-configs/` (the normal set) or `fw/test-configs/full/` (every
variation), one image per file. The first node, `test-build`, names a
board, or a printer config and device, and the checks to run; the rest of
the file is board-mode config nodes:

```kdl
test-build board="btt-skr-mini-e3-v3.0" {
    tick-code
}
neopixel "led" output="main:Neopixel1" { count 1; }
```

The header may also give `clippy`, cargo `features` and bench `set`
options. `cargo fw plan --test-config <file>` prints the checks it asks
for (`test:`), the ELF path (`elf:`) and the equivalent command line
(`same as:`). The resolved options, features and build hash of every file
are pinned in `crates/kiseki-fwbuild/tests/test-configs.pinned`, so a
change to a test config, a board, or the way a node maps to an option
fails that test until the pin is rewritten and its diff reviewed.

`scripts/check-fw.sh` builds the normal set and runs each image's guards
([chapter 10](10-simulator-and-tests.md)); `scripts/check-fw.sh full`
adds the full set and the refusals that only a raw Cargo build can reach
(the options files in `fw/test-configs/refusals/`).
`scripts/check-fw-config.sh` builds nothing: it resolves every board,
every device of the repository's printer configs and the owner's machines,
and many options, with `cargo fw plan`, and runs flash plans as dry runs.
A new board, config, device or option gets a line there.
[`docs/development.md`](../development.md), "Firmware checks: normal and
full", says when each runs.

## Saved images

A `ks-fw` running from a release package saves every image it builds,
under `firmware-builds/<YYYYMMDD>-<release id>/` in the data directory, as
`<board>-<device>-<build hash>.elf` (and `.uf2`) with a key file beside
it (`kiseki_fwbuild::saved`). `flash` and `debug-run` without `--elf` use
a saved image instead of building when its key matches this build
exactly. A checkout saves nothing.

The key holds everything that goes into the image, because the build hash
leaves out the device id and most bench options. It starts with the
*firmware source id*, a SHA-256 over the root `Cargo.toml`, every file
under `fw/` except build output and `fw/vendor/`, and the host crates
`fw/` uses (`kiseki_fwbuild::source`; `ks-fw source-id` prints it). Then
come the board files of the `based-on` chain (or the merged board `ks-fw`
writes when a base comes from the board search), the device, the build hash,
the target, crate, profile and cargo arguments, `DEFMT_LOG`, and the
options file's text. Lines starting with `info` (the compiler, the host,
the release) follow and are not compared; the compiler is deliberately
not part of the key. Last comes a length and digest for each saved file.

A lookup is a hit only if the key matches line by line up to the first
`info` line, every file has its length and digest, and the ELF's own
build hash is the plan's. Anything else is a miss, with the reason, and
the image is rebuilt. Nothing removes old saved images, and removing any
`firmware-builds/` directory is safe.

## Images built on another machine

A printer's computer may be too small to build Rust. Three commands move
the build elsewhere, and all three rely on the firmware source id: the
other machine must have the same firmware source, or it refuses before
running Cargo.

* `ks-fw build-request --out FILE` plans every device of the printer
  config without running Cargo and writes a *request zip*: each device's
  key and the board files it needs. On a machine with Rust,
  `ks-fw build <request.zip> --out images.zip` builds every device and
  writes an *images zip*. Back on the printer, `ks-fw import images.zip`
  checks each image against its key and stores it as a saved image, and
  `ks-fw flash` uses it from there (`kiseki_fwbuild::bundle`,
  `kiseki_fwbuild::remote`).
* `ks-fw build --printer URL` fetches the request from a running daemon,
  builds it, and uploads the images, which the daemon imports
  (`kiseki_fwbuild::daemon`).
* `ks-fw build --use-remote-builder` on the printer serves the request on
  the LAN, port 8781, until a `ks-fw remote-builder --printer HOST` on
  another machine picks it up, builds it and sends the images back
  (`kiseki_fwbuild::listen`). There is no authentication: the LAN is
  trusted.

The zip reader never extracts by name and enforces limits on sizes,
entry counts and names; `fw/README.md`, "The build tool", lists them. The
user's side of all this is in
[Building on another machine](../user/04a-building-on-another-machine.md).

## Flashing

Code: [`crates/kiseki-flash`](../../crates/kiseki-flash/src/lib.rs).

`flash` hands the built image to `kiseki-flash`, a library whose only
contact with the system is its `Env` trait. That is what lets every flow
run in tests against simulated bootloaders. `kiseki_flash::plan` resolves
a request to a `FlashPlan` (the method, how the board will be found, what
is checked, the exact external commands), which `--dry-run` prints.
`kiseki_flash::flash` then runs it. The flow is the same for every
method:

1. **Plan.** The method follows from the board's bootloader and link, or
   from `--flash-method`. A board is found by its device id, then by a
   `previous-id`, or on a port given by hand.
2. **Check before the reset.** The tool holds the device locks for the
   whole run and only reads from the board. It refuses if another host
   owns the board or if the board is moving. It refuses a board with a
   driver enabled unless `--force-release` is given, and a board whose
   state cannot be read unless that is confirmed. It compares the build
   hashes as described [above](#the-build-hash).
3. **Write and verify**, by the method.
4. **Check the come-back.** The flash succeeds only when the board
   answers under its id with this image's build hash and image id.

Heaters are not checked before the reset. Entering a bootloader turns
them off in the firmware; `probe-rs` leaves them as they are.

| method | chosen when | how it writes |
|---|---|---|
| `probe-rs` | `bootloader "none"` on an STM32, or `--flash-method probe-rs` | Requires exactly one debug probe. Reads the chip UID through the probe and compares it with the `uid_hash` the board reported, so that the probe is wired to the right board. Then `download --verify` and `reset`. |
| `katapult` on USB | `bootloader "katapult"`, USB link | Asks the running image to enter Katapult and accepts only the Katapult device that appears on the same USB port path. Kiseki's own Katapult client (`katapult/`) writes each block and reads it back. A board that answers neither Identify nor as Katapult, on its own USB serial port (`cdc_acm`, checked by `usb::tty_driver`), is reset with the 1200-baud touch instead, after the unknown-state and unchecked-identity confirmations. |
| `katapult` on CAN | `bootloader "katapult"`, CAN link | Finds the board by Kiseki discovery and reads its `uid_hash`, whose low 6 bytes are the Katapult CAN UUID. After the bootloader request it waits for that UUID and runs the same Katapult session over CAN (`canflow.rs`, `katapult/can.rs`). |
| `katapult` on a UART | `bootloader "katapult"`, UART link | Holds the port's serial lock for the whole run. Opens the port at Katapult's rate (the board file's `bootloader "katapult" baud=`, else the link's `baud=`) for every CONNECT and the write, at the link's `baud=` for the running image and the come-back check. Sends CONNECT first with a short wait: a waiting Katapult is written directly (identity unchecked). Otherwise Identifies the running image, asks it into Katapult and resends CONNECT on the same port until Katapult answers; then the same Katapult session, and the come-back check by Identify on the port (`uartflow.rs`). No 1200-baud touch: a port that answers neither is refused. |
| `rp2040-rom` | `bootloader "none"` on an RP2040 on USB | Sends the firmware's reboot request and accepts only the ROM boot device on the same USB port path. Speaks PICOBOOT (`picoboot/`): erase and write per sector, every page read back, then reboot. |

A board built for its SD-card bootloader is refused with the advice to
copy the image to the card.

A board whose identity cannot be checked first, such as one already
waiting in its bootloader, or a blank one reached only through a debug
probe (`--dead-board`), needs an explicit confirmation.

On CAN, an image too old to answer the current state reads is still
reset into Katapult, because the bootloader request is frozen across
schemas; its Katapult node is then the one node that appears after the
request. A board named by `--katapult-uuid` that answers the Katapult
query as another firmware's node, such as Klipper's, is first sent that
firmware's reboot request. That path assumes that no Klipper host holds
the board, and cannot verify it.

`ks-fw backup` takes the same entries and confirmations through
`kiseki_flash::backup()`, which first checks `--out` (`prepare`: existing
files asked about, the directory probed) and then runs the same flow with
`Request.backup` set. Inside the Katapult session `write_session` hands
over to `backup::session` after CONNECT's checks: it reads the window with
`client::read_window`, writes the pair (`store_pair`: temporary files,
record first, raw file last, no file replaced unless the user agreed) and
sends COMPLETE. Each method has its own come-back check for it.
`flash()` refuses a request with `backup` set.

The window is always read whole, never only up to what looks like the end
of an image. A restore writes up to the record's length and leaves
the pages past it as they are. Katapult checks only the first word of the
application and the restored firmware ends before them, so they do no
harm; a later backup contains them.

A restore refuses a board whose serial number, Katapult UUID or chip id's
hash differs from the record. When none could be compared, a record of
another board id or device name is refused, and one with the same names is
written only after the user confirms the unchecked identity
(`restore.rs`).

The parts of Katapult's interface that the client relies on are
recorded, with sources, in
[`docs/katapult-interface.md`](../katapult-interface.md); the
assumptions it could not confirm are in `katapult/assumed.rs`.

## Invariants

| invariant | why |
|---|---|
| an image is built from exactly one board file and one device instance | the build hash identifies the pin and input numbering both sides use |
| target, chip feature and optimisation level are checked against the board file | a wrong combination must fail at build time, naming the right command |
| the size assertion is part of the link | an image that is too large must never be produced |
| every function placed in RAM is asserted to be there | a silent fall back to flash would hide a regression |
| boards differ only in generated data | no per-board code paths to keep in step |
| the host's expected build hash and the tool's options come from one module (`kiseki_config::firmware_options`) | a config and the image built for it cannot disagree silently |
| a flash succeeds only when the board comes back with this image | a write that did not take is never reported as done |
