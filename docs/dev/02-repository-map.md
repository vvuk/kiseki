# 2. Repository map

This chapter says what each part of the repository is, how the crates
depend on each other, and where to start reading.

## Top level

| path | contents |
|---|---|
| `crates/` | The root Cargo workspace: every host crate, and the device crates that also build for the host. |
| `fw/` | A **separate** Cargo workspace for the firmware, with its own `Cargo.lock`, `target/` and `.cargo/config.toml`. `cargo test --workspace` at the root does not touch it. |
| `configs/boards/` | Board definition files, `<id>.board.kdl`. |
| `configs/printers/` | Printer configs for real hardware. |
| `data/test-data/` | Test G-code used by tests, docs and hardware tests. |
| `configs/sim/` | Simulator-only boards and the example printers that need them. |
| `web/` | The web front end (Svelte 5, TypeScript, Vite, uPlot): the control, calibration and monitor pages. |
| `docs/` | Design documents and decisions. `docs/user/` and `docs/dev/` are the two guides. |
| `.beans/` | The work tracker: one Markdown file per work item. |
| `.cargo/config.toml` | The cargo aliases `fw`, `test-quick`, `test-gate` and `test-realtime`. |
| `.config/nextest.toml` | The test runner's configuration, including the list of slow tests and the serial step's. |
| `clippy.toml` | The lint that forbids host code from using the OS clock, sleeps and blocking primitives directly. |
| `scripts/` | The check scripts (`check-host.sh`, `check-fw-config.sh`, `check-fw.sh` normal and full, `check-web.sh`, `check-miri.sh`), the landing gate `landing-gate.sh`, and helpers: deploy and remote runner for the printer host, USB capture, agent sync. |
| `AGENTS.md` | The working rules, and which check script runs when. |

## Crates and their dependencies

The crates fall into three groups:

* **device crates**, which are `no_std`, do not allocate, and are compiled
  into the firmware,
* **host crates**,
* the **simulator**, which joins the two by running the device logic on a
  PC.

Device side and what both sides share:

```mermaid
flowchart BT
    proto["kiseki-proto<br/>wire types, codec"]:::wire
    eval["kiseki-motion-eval<br/>integer evaluator"]:::wire
    link["kiseki-link<br/>Link trait, framing"]:::wire
    sup["kiseki-fw-support<br/>rings, step, guards"]:::device
    core["kiseki-fw-core<br/>M, H, L cores"]:::device
    stm["kiseki-fw-stm32<br/>firmware image"]:::device
    rp["kiseki-fw-rp<br/>RP2040 image"]:::device
    sim["kiseki-sim<br/>simulated device"]:::host
    core --> proto
    core --> eval
    core --> link
    core --> sup
    stm --> core
    rp --> core
    sim --> core
```

Host side:

```mermaid
flowchart BT
    host["kiseki-host<br/>client, clock, relay"]:::host
    kdl["kiseki-kdl"]:::host
    board["kiseki-board"]:::host
    config["kiseki-config"]:::host
    thermal["kiseki-thermal"]:::host
    machine["kiseki-machine"]:::host
    gcode["kiseki-gcode"]:::host
    cli["kiseki-cli"]:::host
    dev["kiseki-device"]:::host
    tele["kiseki-telemetry"]:::host
    mon["kiseki-monitor"]:::host
    api["kiseki-api"]:::host
    daemon["kiseki-printer"]:::host
    fwb["kiseki-fwbuild<br/>ks-fw, cargo fw"]:::host
    flash["kiseki-flash"]:::host
    uf2["kiseki-uf2"]:::host
    term["kiseki-term"]:::host
    board --> kdl
    config --> kdl
    config --> board
    config --> thermal
    machine --> host
    machine --> config
    machine --> thermal
    machine --> tele
    gcode --> machine
    cli --> gcode
    cli --> machine
    mon --> tele
    daemon --> mon
    cli --> mon
    daemon --> gcode
    daemon --> api
    cli --> api
    dev --> host
    dev --> machine
    dev --> config
    dev --> board
    dev --> gcode
    dev --> sim
    fwb --> config
    fwb --> flash
    fwb --> uf2
    flash --> host
    flash --> uf2
    kdl --> term
    daemon --> term
    cli --> term
    dev --> term
    fwb --> term
    flash --> term
```

The diagrams leave out some edges to stay readable. Every host crate that
waits or sleeps uses `kiseki-time`; the four user programs (`ks-printer`,
`ks`, `ks-device`, `ks-fw`) use `kiseki-term`. `kiseki-host` uses the three wire
crates. The firmware's `build.rs` uses `kiseki-board`. `kiseki-monitor`
is a library of `kiseki-telemetry` and `kiseki-httpd`: it holds a stream's
history and serves it, shares no code with the machine layer, and is used by
the daemon, `ks monitor` and `ks-printer replay`.

### Device crates

| crate | contents | start reading at |
|---|---|---|
| [`kiseki-proto`](../../crates/kiseki-proto/src/lib.rs) | The wire types, which are the schema; the endpoint and topic tables; `SCHEMA_HASH`; the codec. | the `kiseki_endpoints!` table near the end of `lib.rs` |
| [`kiseki-motion-eval`](../../crates/kiseki-motion-eval/src/lib.rs) | The one definition of how a segment becomes motor position: `Segment`, `validate`, `prepare`, `Evaluator`. | the module documentation in `lib.rs` |
| [`kiseki-link`](../../crates/kiseki-link/src/lib.rs) | The `Link` trait; stream framing (`cobs.rs`); CAN framing and discovery; the host-side links: in-memory, virtual-time, serial and SocketCAN. | `lib.rs`, then `cobs.rs` |
| [`kiseki-fw-core`](../../crates/kiseki-fw-core/src/lib.rs) | All device logic that does not touch hardware, as three cores (`motion.rs`, `house.rs`, `link.rs`) joined by `shared.rs`. `ctx.rs` runs them the way the firmware and the simulator do. | the module documentation in `lib.rs`, then `ctx.rs` |
| [`kiseki-fw-support`](../../fw/kiseki-fw-support/src/lib.rs) | Firmware pieces that can be tested on the host: SPSC rings, the interrupt-owned cell, step pulse generation, the overrun guard, the logger's ring, CAN bit timing, boot checks, the LDC1612 driver. | `step.rs` and `spsc.rs` |

`kiseki-fw-support` lives under `fw/` but is also a dependency of
`kiseki-fw-core` and `kiseki-sim`, so the root workspace compiles it too.

### Firmware workspace (`fw/`)

| path | contents |
|---|---|
| [`fw/kiseki-fw-stm32`](../../fw/kiseki-fw-stm32/src/main.rs) | The one firmware crate for every STM32 family, on the Embassy HAL. Boards differ only in data that `build.rs` generates from the board file. Chip families differ in `src/chip/<family>.rs`. |
| [`fw/kiseki-fw-rp`](../../fw/kiseki-fw-rp/src/main.rs) | The RP2040 firmware: a probe-only device for the BTT Eddy USB ([`docs/rp2040.md`](../rp2040.md)). |
| `fw/kiseki-fw-support` | See above. |
| `fw/step-time-bench` | A standalone benchmark of the timed step placement code ([chapter 6](06-step-output-and-drivers.md)). |
| `fw/check-tick-code.sh` | Disassembles the image and fails if the motion tick's code calls wide-arithmetic helpers or outgrows its bounds ([chapter 10](10-simulator-and-tests.md)). |
| `fw/check-stack-frames.sh`, `fw/check-stack-frames-test.sh` | Run by `cargo fw` after linking an image with the stack below the statics (STM32F103): fails on any function frame larger than the budget that keeps an overflow's first write in the reserved range below the SRAM, or one it cannot size; and its self-test. |
| `fw/llvm-tools.sh` | Finds the LLVM tools for both guards, on PATH or in the Rust toolchain. |
| [`fw/README.md`](../../fw/README.md) | The firmware reference: every build option, flashing, behaviour notes. |

[Chapter 5](05-firmware-architecture.md) lists the firmware's source
files.

### Host crates

| crate | contents | start reading at |
|---|---|---|
| [`kiseki-time`](../../crates/kiseki-time/src/lib.rs) | `Clock` (real or virtual), `Monitor`, `Lock`, `World`. Every host timer, sleep and blocking wait goes through it. | the module documentation |
| [`kiseki-host`](../../crates/kiseki-host/src/lib.rs) | The client of one device: `Client` (requests and events), `ClockModel`, `Mirror` and `Streamer` for motion, the relay `Hub`, triggered moves, TMC2209 configuration. | `Client` in `lib.rs`, then `clock.rs` |
| [`kiseki-kdl`](../../crates/kiseki-kdl/src/lib.rs) | Strict KDL parsing shared by both file formats: diagnostics with locations, suggestions, the merge/remove layering of `include` and `based-on`. | `lib.rs`, `merge.rs` |
| [`kiseki-board`](../../crates/kiseki-board/src/lib.rs) | Loads and validates board files; the board hash and the build hash; the firmware build options and the table from chip to build target. | `model.rs` |
| [`kiseki-config`](../../crates/kiseki-config/src/lib.rs) | Loads a printer config and validates it against the board files, giving a typed `PrinterConfig`. Derives the firmware options a device needs. | `lib.rs`, then `parse.rs` |
| [`kiseki-thermal`](../../crates/kiseki-thermal/src/lib.rs) | Pure thermal maths: sensor curves, controllers, model fit, runaway monitor, simulated plant. | `sensor.rs`, `control.rs` |
| [`kiseki-machine`](../../crates/kiseki-machine/src/machine.rs) | The machine layer: bring-up, state machine, faults, kinematics, the print-time queue, lookahead, segment generation, homing, probing, Z tilt, bed mesh, thermal control. | `State` and `Machine` in `machine.rs`, then `queue.rs` |
| [`kiseki-gcode`](../../crates/kiseki-gcode/src/lib.rs) | G-code parsing and modal state (`Interpreter`), macros, and the print job runner (`job.rs`). | the table at the top of `lib.rs` |
| [`kiseki-api`](../../crates/kiseki-api/src/lib.rs) | The wire types of the daemon API: envelope, methods, results, errors, topics and the state document. No I/O. | `lib.rs` |
| [`kiseki-printer`](../../crates/kiseki-printer/src/lib.rs) | The host daemon (binary `ks-printer`) and its one-shot modes: the command queue, the Unix socket and WebSocket server, uploads, the job journal, eddy calibration sessions. | `core.rs`, `oneshot.rs`, `server.rs` |
| [`kiseki-cli`](../../crates/kiseki-cli/src/main.rs) | The client (binary `ks`) of a running daemon: one function per command (`client.rs`), the interactive console with its line editor, and the full-screen TUI. | the usage text in `main.rs`, then `client.rs` |
| [`kiseki-device`](../../crates/kiseki-device/src/main.rs) | The device-level (binary `ks-device`) debug tool. | the usage text in `main.rs` |
| [`kiseki-httpd`](../../crates/kiseki-httpd/src/lib.rs) | A small synchronous HTTP and WebSocket front shared by the daemon and `ks-printer replay`. | `lib.rs` |
| [`kiseki-telemetry`](../../crates/kiseki-telemetry/src/lib.rs) | The record types of the telemetry stream (newline-delimited JSON). | `lib.rs` |
| [`kiseki-monitor`](../../crates/kiseki-monitor/src/lib.rs) | The monitor's library: stream history (byte budget), the WebSocket feed and range reply the daemon serves, recordings and replay pacing. No binary: the terminal UI is `ks monitor`. | `lib.rs` |
| [`kiseki-fwbuild`](../../crates/kiseki-fwbuild/src/main.rs) | (binary `ks-fw`) `cargo fw`: resolves the build options of a device, picks the crate, target and profile, and runs cargo in `fw/`. | [chapter 11](11-build-system.md) |
| [`kiseki-flash`](../../crates/kiseki-flash/src/lib.rs) | The flash step behind `ks-fw flash`: probe-rs, Katapult over USB and CAN, and the RP2040 ROM bootloader. All system access goes through one `Env` trait, so the flows are tested against simulated bootloaders. | `lib.rs`, then `flow.rs` |
| [`kiseki-uf2`](../../crates/kiseki-uf2/src/lib.rs) | (binary `ks-uf2`) Converts an ELF to a UF2 file for the RP2040. | `lib.rs` |
| [`kiseki-term`](../../crates/kiseki-term/src/lib.rs) | Terminal output of the programs (`docs/development.md`, "CLI messages"): the three styles (bold, yellow notice, red failure) on `anstyle`, `Message` (what happened, details, one `help:`, a list), the `Term` trait with `StdTerm` (`anstream`: styles stripped per stream), `banner`, `labelled`. | `lib.rs`, `message.rs`, `term.rs` |

### Simulator

[`kiseki-sim`](../../crates/kiseki-sim/src/lib.rs) runs the cores of
`kiseki-fw-core` behind simulated hardware: a deliberately drifting clock,
TMC2209 register files, an LDC1612, an ADXL345 or LIS2DW12 (`accel.rs`), a thermal plant and a model of the
firmware's transmit queue. It runs either on a thread in real time or as
events of a virtual-time `World`. The `ks-sim` binary serves one
simulated device on a pty or a SocketCAN interface.

`kiseki_machine::sim` (behind the `sim` feature) builds a whole simulated
printer from a printer config, with a mechanical plant (`sim/plant.rs`) for a
config with an accelerometer. [Chapter 10](10-simulator-and-tests.md) has
the details.

## Data files

| path | format | read by |
|---|---|---|
| `configs/boards/*.board.kdl` | board definition ([`docs/board-definition.md`](../board-definition.md)) | `kiseki-board`, and through it the firmware build and `kiseki-config` |
| `configs/printers/*.kdl`, `configs/sim/*.kdl` | printer config ([`docs/config.md`](../config.md)) | `kiseki-config` |
| `configs/printers/*.gcode` | test programs | `ks-printer run` and `exec --file`, tests |

A board file's id is its file name. The firmware is built from one board
file for one of its links, and reports a *build hash* when it identifies
itself: the board file's hash combined with the link and the image's build
options. The host computes the same hash from the printer config and
refuses a mismatch. An image built with other options than the config asks
for is therefore caught at connect.

## Documents

`docs/decisions.md` holds the decisions that constrain future work, the
register of `unsafe` code and the open questions. The subject documents
(`protocol.md`, `motion.md`, `thermal.md` and others) hold the detail and
are linked from the chapters of this guide.

## Work tracking

Work items are *beans*: Markdown files in `.beans/`, managed with the
`beans` CLI (`beans list`, `beans show <id>`). Ids look like `ksk-2823`.
A completed bean ends with a "Summary of Changes" section, which records
why the code looks as it does. Documents and code comments cite beans by
id.

Every test that needs real hardware is a bean titled `hwtest NNN`.
[Chapter 12](12-status.md) summarises them.

## Where to start for a given question

| question | start at |
|---|---|
| what does message X carry? | `crates/kiseki-proto/src/lib.rs`, the type and its doc comment |
| what does the device do with request X? | `crates/kiseki-fw-core/src/link.rs` (routing), then `motion.rs` or `house.rs` |
| why did the device fault? | `FaultCode` in `kiseki-proto`, then the raising site in fw-core |
| how is a move planned? | `crates/kiseki-machine/src/queue.rs`, `lookahead.rs`, `trajectory.rs` |
| what does the firmware do at boot? | `fw/kiseki-fw-stm32/src/main.rs` `main` |
| what does one motion tick do? | `fw/kiseki-fw-stm32/src/motion.rs` `MotionSide::run`, then `kiseki_fw_core::MotionCtx` |
| what does a board build option do? | `fw/kiseki-fw-stm32/build.rs`, `fw/README.md`, `crates/kiseki-board/src/build_options.rs` |
| how is an image built or flashed? | `crates/kiseki-fwbuild/src/plan.rs`, `crates/kiseki-flash/src/lib.rs` |
| what does the daemon do with request X? | `crates/kiseki-api` (method and class), then `crates/kiseki-printer/src/core.rs` |
| what does a config node mean? | `docs/config.md`, `crates/kiseki-config/src/parse.rs` |
