# 2. Repository map

This chapter says what each part of the repository holds, how the crates
depend on one another and where to start reading for a given question.
Read [chapter 1](01-overview.md) first: it explains the host, the
devices and the shared code that the crates implement.

## Two workspaces

The repository has two Cargo workspaces.

The root workspace, `Cargo.toml`, holds every crate under `crates/`:
the host programs and libraries, the simulator, and the device crates
that are shared with the host. Its tests run on the PC.

The firmware workspace, `fw/Cargo.toml`, holds the firmware images. It
has its own `Cargo.lock`, `target/` and `.cargo/config.toml`, and builds
for the microcontroller targets. `cargo test --workspace` at the root
does not reach it. Images are built with `cargo fw`
([chapter 11](11-build-system.md)), not with a bare `cargo build`.

One crate belongs to both. `kiseki-fw-support` lives in `fw/` but is a
dependency of `kiseki-fw-core`, `kiseki-sim` and `kiseki-fwbuild`, so
the root workspace compiles and tests it too.

## Top level

| path | contents |
|---|---|
| `crates/` | the root workspace: every host crate, the simulator and the device crates the host shares |
| `fw/` | the firmware workspace, its image guards and its test configs |
| `configs/boards/` | board files, `<id>.board.kdl` |
| `configs/printers/` | representative printer configs, pinned by tests and run on the simulator |
| `configs/machines/` | the configs of the printers that hardware tests run on |
| `configs/sim/` | simulator-only boards, and the printer configs that need them |
| `examples/plugins/` | example plugins, each a package that can be copied out of the repository; members of the root workspace, so the checks build and test them, and in no release package |
| `data/test-data/` | G-code programs used by tests, documents and hardware tests |
| `web/` | the web front end (Svelte 5, TypeScript, Vite, uPlot) |
| `docs/` | the two guides (`docs/user/`, `docs/dev/`), the reference documents, the decisions and the proposals |
| `scripts/` | the check scripts and the landing gate, release packaging and installation, deployment to a printer host, USB capture |
| `.cargo/config.toml` | the cargo aliases `fw`, `test-quick`, `test-gate` and `test-realtime`, and the cross-build settings |
| `.config/nextest.toml` | the test runner's profiles, with the list of slow tests and of the serial real-time tests |
| `clippy.toml` | the lint that keeps host code from using the system clock, sleeps and blocking primitives directly |
| `.github/workflows/` | the release build and the publication of the HTML guides |
| `AGENTS.md` | the working rules for changing the code, and which check runs when |

[`docs/development.md`](../development.md) explains the checks, the
slow tests and the cross-build.

## Crates and their dependencies

The crates fall into three groups:

* the *device crates*, which are `no_std`, never allocate and are
  compiled into the firmware;
* the *host crates*;
* the *simulator*, which runs the device crates on a PC behind simulated
  hardware.

Three of the device crates, `kiseki-proto`, `kiseki-motion-eval` and
`kiseki-link`, are also used by the host. They are the wire between the
two halves, and the diagrams mark them so.

### The device side

```mermaid
flowchart BT
    proto["kiseki-proto<br/>wire types, codec"]:::wire
    eval["kiseki-motion-eval<br/>integer evaluator"]:::wire
    link["kiseki-link<br/>Link trait, framing"]:::wire
    sup["kiseki-fw-support<br/>rings, step output, guards"]:::device
    core["kiseki-fw-core<br/>M, H and L cores"]:::device
    stm["kiseki-fw-stm32<br/>STM32 image"]:::device
    rp["kiseki-fw-rp<br/>RP2040 image"]:::device
    sim["kiseki-sim<br/>simulated device"]:::host
    linux["kiseki-linux<br/>device in a process"]:::host
    host["kiseki-host<br/>client of a device"]:::host
    sup --> proto
    core --> proto
    core --> eval
    core --> link
    core --> sup
    stm --> core
    rp --> core
    sim --> core
    linux --> core
    host --> proto
    host --> eval
    host --> link
```

The firmware images also use the three wire crates directly, and
`kiseki-sim` and `kiseki-linux` use `kiseki-fw-support`; those edges are
left out. Both
firmware build scripts use `kiseki-board` to read the board file, and so
does `kiseki-fw-support` when its `build` feature is on. On the host,
`kiseki-link` uses `kiseki-time` (its `std` feature) for the waits of
its host-side links.

### The host libraries

```mermaid
flowchart BT
    kdl["kiseki-kdl"]:::host
    board["kiseki-board"]:::host
    thermal["kiseki-thermal"]:::host
    api["kiseki-api"]:::host
    config["kiseki-config"]:::host
    host["kiseki-host"]:::host
    tele["kiseki-telemetry"]:::host
    machine["kiseki-machine"]:::host
    gcode["kiseki-gcode"]:::host
    board --> kdl
    config --> kdl
    config --> board
    config --> thermal
    config --> api
    machine --> config
    machine --> thermal
    machine --> host
    machine --> tele
    gcode --> machine
    gcode --> api
```

This is the stack that turns a config and G-code into segments.
`kiseki-machine` also uses `kiseki-board`, the wire crates and
`kiseki-linux` (to start a device that is a process), and with its `sim`
feature it uses `kiseki-sim` to build a simulated printer.
Every host crate that waits, sleeps or blocks does it through
`kiseki-time`; those edges are left out of all the diagrams.

### The programs

```mermaid
flowchart BT
    gcode["kiseki-gcode"]:::host
    api["kiseki-api"]:::host
    config["kiseki-config"]:::host
    host["kiseki-host"]:::host
    sim["kiseki-sim"]:::host
    httpd["kiseki-httpd"]:::host
    tele["kiseki-telemetry"]:::host
    mon["kiseki-monitor"]:::host
    uf2["kiseki-uf2<br/>ks-uf2"]:::host
    flash["kiseki-flash"]:::host
    daemon["kiseki-printer<br/>ks-printer"]:::host
    cli["kiseki-cli<br/>ks"]:::host
    tui["kiseki-tui<br/>ks-tui"]:::host
    gui["kiseki-gui<br/>ks-gui"]:::host
    moon["kiseki-moonraker<br/>ks-moonraker"]:::host
    dev["kiseki-device<br/>ks-device"]:::host
    ext["kiseki-ext"]:::host
    fwb["kiseki-fwbuild<br/>ks-fw"]:::host
    mon --> tele
    mon --> httpd
    daemon --> gcode
    daemon --> mon
    daemon --> httpd
    ext --> api
    cli --> api
    cli --> mon
    tui --> cli
    gui --> api
    gui --> httpd
    moon --> api
    moon --> httpd
    dev --> gcode
    dev --> sim
    flash --> host
    flash --> uf2
    fwb --> config
    fwb --> flash
    fwb --> httpd
```

The clients `ks`, `ks-tui`, `ks-gui` and `ks-moonraker` share no code
with the machine layer: they reach the daemon only through the API types
of `kiseki-api`. `ks-tui` uses the client, console runner and line editor
of `kiseki-cli`'s library. `ks-device` and `ks-fw` work without a
daemon, so they link the layers they need directly.

A plugin's program is built outside this repository and links
`kiseki-ext`, which needs only `kiseki-api`. The daemon uses `kiseki-ext`
in its tests alone. A plugin's motion stage links `kiseki-stage`, which
needs nothing; `kiseki-machine` and `kiseki-config` take the types of a
stage from it, and `kiseki-printer` the loader.

The user programs print through `kiseki-term`, and so do `kiseki-kdl`
for its diagnostics and `kiseki-flash` for its progress. Those edges are
left out. Some edges that the diagrams would draw twice are also left
out: the daemon uses `kiseki-api`,
`kiseki-host` and `kiseki-config` as well as `kiseki-gcode`, and
`kiseki-fwbuild` uses `kiseki-board`, `kiseki-uf2` and `kiseki-api`.

### The binaries

| binary | crate | what it is |
|---|---|---|
| `ks-printer` | `kiseki-printer` | the daemon (`serve`) and its one-shot modes (`check`, `run`, `exec`, `token`, `replay`) |
| `ks` | `kiseki-cli` | the client of a running daemon |
| `ks-tui` | `kiseki-tui` | the full-screen terminal interface; `ks tui` starts it |
| `ks-gui` | `kiseki-gui` | the touchscreen interface on a Linux framebuffer (GPL-3.0 binary: it links Slint) |
| `ks-moonraker` | `kiseki-moonraker` | a Moonraker-compatible API in front of the daemon |
| `ks-device` | `kiseki-device` | the device-level debug and bench tool |
| `ks-fw` | `kiseki-fwbuild` | the firmware build and flash tool, run as `cargo fw` |
| `ks-uf2` | `kiseki-uf2` | converts an ELF file to a UF2 file for the RP2040 |
| `ks-sim` | `kiseki-sim` | serves one simulated device on a pty or a SocketCAN interface |
| `ks-schema-dump` | `kiseki-proto` | writes the protocol schema to a file, for calls by name to a device |

## Device crates

| crate | contents | start reading at |
|---|---|---|
| [`kiseki-proto`](../../crates/kiseki-proto/src/lib.rs) | The wire types, which are the protocol's schema; the endpoint and topic tables; `SCHEMA_HASH`; the codec. | the `kiseki_endpoints!` table near the end of `lib.rs` |
| [`kiseki-motion-eval`](../../crates/kiseki-motion-eval/src/lib.rs) | The one definition of how a segment becomes motor position: `Segment`, `validate`, `prepare`, `Evaluator`. | the module documentation in `lib.rs` |
| [`kiseki-link`](../../crates/kiseki-link/src/lib.rs) | The `Link` trait; stream framing (`cobs.rs`); CAN framing (`can.rs`) and discovery (`can_discovery.rs`); the host-side links: in memory, in virtual time, serial and SocketCAN. | `lib.rs`, then `cobs.rs` |
| [`kiseki-fw-core`](../../crates/kiseki-fw-core/src/lib.rs) | All device logic that does not touch hardware, as three cores (`motion.rs`, `house.rs`, `link.rs`) joined by `shared.rs`. `ctx.rs` runs them the way the firmware and the simulator do. | the module documentation in `lib.rs`, then `ctx.rs` |
| [`kiseki-fw-support`](../../fw/kiseki-fw-support/src/lib.rs) | Firmware pieces that can be tested on the host: lock-free rings, the interrupt-owned cell, step pulse generation, the overrun guard, the logger's ring, CAN bit timing, boot checks, the LDC1612 driver, and the code generation the build scripts use. | `step.rs` and `spsc.rs` |

## Firmware workspace

| path | contents |
|---|---|
| [`fw/kiseki-fw-stm32`](../../fw/kiseki-fw-stm32/src/main.rs) | The one firmware crate for every STM32 chip, on the Embassy HAL. Boards differ only in data that `build.rs` generates from the board file; chip families differ in `src/chip/` (`g0.rs`, `h7.rs`, `f1.rs`). |
| [`fw/kiseki-fw-rp`](../../fw/kiseki-fw-rp/src/main.rs) | The RP2040 firmware: a probe-only device for the BTT Eddy USB ([`docs/rp2040.md`](../rp2040.md)). |
| `fw/kiseki-fw-support` | Described above. |
| [`fw/rp-pio-can`](../../fw/rp-pio-can/README.md) | A CAN controller for the RP2040 made from one PIO block. A standalone crate, MIT OR Apache-2.0, that depends on no Kiseki crate. |
| `fw/step-time-bench` | A standalone benchmark of the timed step placement code ([chapter 6](06-step-output-and-drivers.md)). |
| `fw/test-configs/` | One image per file, built by the firmware check; variations in `full/`, expected refusals in `refusals/`. |
| `fw/check-tick-code.sh` | Disassembles an image and fails if the motion tick calls wide-arithmetic helpers or outgrows its bounds ([chapter 10](10-simulator-and-tests.md)). |
| `fw/check-stack-frames.sh` | Run by `cargo fw` on an STM32F103 image, whose stack sits below its statics. It fails on a function frame too large for an overflow to be caught, or one it cannot size. `check-stack-frames-test.sh` is its self-test. |
| `fw/check-boot-stack.sh` | Walks the deepest call chain at boot of an STM32F103 image and fails if it exceeds the stack. |
| `fw/check-h7-ram.sh` | Checks that an STM32H7 image places in the DTCM only the statics that DMA never touches. |
| `fw/check-rp-ram.sh` | Checks that an RP2040 image runs from SRAM: only the boot path in flash, the stack at the start of the SRAM; and the step pulse wait's loop. `check-rp-ram-test.sh` is its self-test. |
| `fw/llvm-tools.sh` | Finds the LLVM tools for these guards, on `PATH` or in the Rust toolchain. |
| `fw/rustc-remap.sh` | A compiler wrapper that keeps the build machine's paths out of the image, so the image size does not depend on where the tree is. |
| [`fw/README.md`](../../fw/README.md) | The firmware reference: every build option, the images and their size budgets, flashing. |

[Chapter 5](05-firmware-architecture.md) lists the firmware's source
files.

## Host crates

| crate | contents | start reading at |
|---|---|---|
| [`kiseki-time`](../../crates/kiseki-time/src/lib.rs) | `Clock` (real or virtual), `Monitor`, `Lock` and `World`. Every host timer, sleep and blocking wait goes through it. | the module documentation |
| [`kiseki-host`](../../crates/kiseki-host/src/lib.rs) | The client of one device: `Client` (requests and events), `ClockModel`, `Mirror` and `Streamer` for motion, the relay `Hub` for triggered stops, triggered moves, CAN discovery, TMC2209 and TMC5160 configuration. | `Client` in `lib.rs`, then `clock.rs` |
| [`kiseki-kdl`](../../crates/kiseki-kdl/src/lib.rs) | Strict KDL parsing shared by board files and printer configs: diagnostics with locations and suggestions, and the merging of `include` and `based-on`. | `lib.rs`, then `merge.rs` |
| [`kiseki-board`](../../crates/kiseki-board/src/lib.rs) | Loads and validates board files. Computes the board hash and the build hash. Defines the firmware build options and the table from chip to build target. | `model.rs` |
| [`kiseki-config`](../../crates/kiseki-config/src/lib.rs) | Loads a printer config and validates it against the board files, giving a typed `PrinterConfig`. Derives the firmware options each device needs, and the kinematics. | `lib.rs`, then `parse.rs` |
| [`kiseki-thermal`](../../crates/kiseki-thermal/src/lib.rs) | Thermal arithmetic without I/O: sensor curves, controllers, model fit, runaway monitor, a simulated plant. | `sensor.rs`, `control.rs` |
| [`kiseki-machine`](../../crates/kiseki-machine/src/machine.rs) | The machine layer: bring-up, the state machine, faults, the print-time queue, lookahead, input shaping, segment generation, homing, probing, Z tilt, bed mesh, resonance measurement, thermal control. | `State` and `Machine` in `machine.rs`, then `queue.rs` |
| [`kiseki-gcode`](../../crates/kiseki-gcode/src/lib.rs) | G-code parsing and modal state (`Interpreter`), arcs, macros, object exclusion, and the print job runner (`job.rs`). | the table at the top of `lib.rs` |
| [`kiseki-api`](../../crates/kiseki-api/src/lib.rs) | The types of the daemon's API: envelope, methods, results, errors, topics and the object model. No I/O. | `lib.rs` |
| [`kiseki-printer`](../../crates/kiseki-printer/src/lib.rs) | The daemon and its one-shot modes: the command queue, the Unix socket and WebSocket server, API tokens and password, uploads, the job journal, the monitor feed, eddy calibration sessions, firmware requests. | `core.rs`, `oneshot.rs`, `server.rs` |
| [`kiseki-ext`](../../crates/kiseki-ext/src/lib.rs) | The client library for a plugin's program in Rust: the connection to the daemon, commands and sessions, typed calls, daemon time. `examples/tune` is a whole plugin. | `lib.rs`, then the example |
| [`kiseki-stage`](../../crates/kiseki-stage/src/lib.rs) | A plugin's motion stage: the trait it implements, the C ABI and the macro that exports it from a shared library, and, with the feature `load`, the loader. | `lib.rs`, then `abi.rs` |
| [`kiseki-cli`](../../crates/kiseki-cli/src/main.rs) | The `ks` client. Nearly all of it is the library `kiseki_cli`: the command line (`cli.rs`), the connection and command words (`client.rs`), the console runner (`console.rs`), the line editor (`editor.rs`), `ks monitor`'s reader and recorder (`monitor_cmd.rs`), and `ks tui`, which starts `ks-tui` (`tui.rs`; `ks monitor` on a terminal starts it too). | `cli.rs`, then `client.rs` |
| [`kiseki-tui`](../../crates/kiseki-tui/src/lib.rs) | `ks-tui`: the shell with its tabs, the dashboard, the console tab, the Monitor tab with its own feed connection (`feed.rs`, `monitor.rs`), and the emergency stop on its own thread and connection. | the module documentation in `lib.rs` |
| [`kiseki-gui`](../../crates/kiseki-gui/src/lib.rs) | `ks-gui`: the screens in Slint's language (`ui/`), our Slint platform over the software renderer (`platform.rs`), the frame and its back ends (framebuffer, preview, memory), the model from a state document, the web's palettes. Its binary links Slint under GPL-3.0; no other crate may depend on it. | `README.md`, then `platform.rs` |
| [`kiseki-moonraker`](../../crates/kiseki-moonraker/src/lib.rs) | `ks-moonraker`: a client of the daemon that serves Moonraker's HTTP routes and JSON-RPC WebSocket, built from the daemon's object model. | the module documentation in `lib.rs` |
| [`kiseki-device`](../../crates/kiseki-device/src/main.rs) | `ks-device`: talks to one device without a daemon, for debugging and bench work. | the command line in `cli.rs` |
| [`kiseki-httpd`](../../crates/kiseki-httpd/src/lib.rs) | A small synchronous HTTP and WebSocket server, used by the daemon, `ks-printer replay`, `ks-moonraker` and `ks-fw`. | `lib.rs` |
| [`kiseki-telemetry`](../../crates/kiseki-telemetry/src/lib.rs) | The record types of the telemetry stream (newline-delimited JSON). | `lib.rs` |
| [`kiseki-monitor`](../../crates/kiseki-monitor/src/lib.rs) | The monitor's library: the stream's history within a byte budget, the WebSocket feed and range reply the daemon serves, recordings and replay pacing. It has no binary; the terminal view is `ks-tui`'s Monitor tab. | `lib.rs` |
| [`kiseki-fwbuild`](../../crates/kiseki-fwbuild/src/main.rs) | `ks-fw`, run as `cargo fw`: resolves a device's build options, picks the crate, target and profile, runs cargo in `fw/`, and flashes. | [chapter 11](11-build-system.md) |
| [`kiseki-flash`](../../crates/kiseki-flash/src/lib.rs) | The flash step behind `ks-fw flash`: probe-rs, Katapult over USB and CAN, and the RP2040 ROM bootloader. All system access goes through one `Env` trait, so each flow can run against simulated bootloaders. | `lib.rs`, then `flow.rs` |
| [`kiseki-uf2`](../../crates/kiseki-uf2/src/lib.rs) | `ks-uf2`: converts an ELF file to a UF2 file for the RP2040 ROM bootloader. | `lib.rs` |
| [`kiseki-term`](../../crates/kiseki-term/src/lib.rs) | The terminal output of every program: three styles (bold, a yellow notice, a red failure), `Message` (what happened, details, one `help:` line, a list), and the `Term` trait with `StdTerm`, which strips the styles from a stream that is not a terminal. The rules are in "CLI messages" in [`docs/development.md`](../development.md). | `lib.rs`, `message.rs`, `term.rs` |

## A device on the Linux host

[`kiseki-linux`](../../crates/kiseki-linux/src/lib.rs) is a device that runs
as a process of the printer's Linux host, for a sensor wired to the host
itself (`mcu "linux"` in a board file). `device.rs` runs the firmware core
and, on a second thread, the firmware's accelerometer task
(`kiseki_fw_support::accel_task`, on the host's clock through its `TaskTime`
trait); `spidev_bus.rs` is its SPI. `process.rs` has both ends of the
process: the daemon starts `ks-printer` again with the arguments of
`spec.rs` and one end of a socket pair as its standard input, and the
process lives as long as that link. The link is an ordinary `SerialLink`
with the stream framing.

## The simulator

[`kiseki-sim`](../../crates/kiseki-sim/src/lib.rs) runs the cores of
`kiseki-fw-core` behind simulated hardware: a clock that drifts on
purpose, the four step outputs, TMC2209 and TMC5160 drivers, an
LDC1612, an ADXL345 or LIS2DW12 accelerometer (`accel.rs`), a thermal
plant, and a model of the firmware's transmit queue. It runs either on
a thread in real time or as events of a virtual-time `World`. The `ks-sim` binary serves one
simulated device on a pty or a SocketCAN interface.

`kiseki_machine::sim`, behind the `sim` feature, builds a whole
simulated printer from a printer config. A config with an accelerometer
also gets a mechanical plant (`sim/plant.rs`).
[Chapter 10](10-simulator-and-tests.md) describes both.

## Data files

| path | format | read by |
|---|---|---|
| `configs/boards/*.board.kdl` | board file ([`docs/board-definition.md`](../board-definition.md)) | `kiseki-board`, and through it the firmware build and `kiseki-config` |
| `configs/printers/*.kdl`, `configs/machines/*.kdl`, `configs/sim/*.kdl` | printer config ([`docs/config.md`](../config.md)) | `kiseki-config` |
| `data/test-data/*.gcode` | G-code programs | `ks-printer run`, `ks-printer exec --file`, tests |
| `fw/test-configs/*.kdl` | firmware build options for one image | `cargo fw build --test-config` |

A board file's id is its file name. A firmware image is built from one
board file for one of its links, and reports a *build hash* that the
host checks against the printer config when it connects. "Identifying an
image" in [chapter 11](11-build-system.md#identifying-an-image) explains
the hash.

## Documents

[`docs/decisions.md`](../decisions.md) holds the decisions that
constrain future work, the register of `unsafe` code and the open
questions. The reference documents at the top of `docs/`, such as
[`protocol.md`](../protocol.md), [`motion.md`](../motion.md) and
[`thermal.md`](../thermal.md), give the full facts of one subject each,
and the chapters of this guide link to them. A design that is not yet
fully built has a proposal in `docs/proposals/`.

Work items, including every hardware test, are kept in the project's
issue tracker, outside the repository.
[Chapter 12](12-status.md) gives the state of each feature.

## Where to start

| question | start at |
|---|---|
| What does message X carry? | `crates/kiseki-proto/src/lib.rs`, the type and its doc comment |
| What does the device do with request X? | `crates/kiseki-fw-core/src/link.rs` for the routing, then `motion.rs` or `house.rs` |
| Why did the device fault? | `FaultCode` in `kiseki-proto`, then the place in `kiseki-fw-core` that raises it |
| How is a move planned? | `crates/kiseki-machine/src/queue.rs`, `lookahead.rs`, `trajectory.rs` |
| What does the firmware do at boot? | `main` in `fw/kiseki-fw-stm32/src/main.rs` |
| What does one motion tick do? | `MotionSide::run` in `fw/kiseki-fw-stm32/src/motion.rs`, then `kiseki_fw_core::MotionCtx` |
| What does a build option do? | `crates/kiseki-board/src/build_options.rs`, `fw/kiseki-fw-stm32/build.rs`, `fw/README.md` |
| How is an image built or flashed? | `crates/kiseki-fwbuild/src/plan.rs`, `crates/kiseki-flash/src/lib.rs` |
| What does the daemon do with request X? | `crates/kiseki-api` for the method, then `crates/kiseki-printer/src/core.rs` |
| What does a config node mean? | [`docs/config.md`](../config.md), then `crates/kiseki-config/src/parse.rs` |
