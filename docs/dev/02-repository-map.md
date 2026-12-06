# 2. Repository map

The repository holds two Cargo workspaces, the board and printer data files,
a web front end, the documentation and the work tracker. This chapter says
what each part is, how the crates depend on each other, and where to start
reading for each area.

## Top level

| path | what |
|---|---|
| `crates/` | the root Cargo workspace: every host crate and the device crates that also build for the host |
| `fw/` | a **separate** Cargo workspace for device firmware (its own `Cargo.toml`, `Cargo.lock`, `target/` and `.cargo/config.toml`); `cargo test --workspace` at the root does not touch it |
| `configs/boards/` | real board definition files, `<id>.board.kdl` |
| `configs/printers/` | printer configs for real hardware, test G-code |
| `configs/sim/` | simulator-only boards and the example printers that need them |
| `web/` | web front end (Svelte 5, TypeScript, Vite, uPlot): the live monitor page (`#/monitor`, fed by `kiseki-monitor --web`), the control page (`#/control`) and the eddy calibration page (`#/calibration`), both fed by `kiseki-printer` |
| `.cargo/config.toml` | the `cargo build-fw` alias (also `build-firmware`) and the `cargo test-quick` / `test-gate` aliases |
| `.config/nextest.toml` | the test runner configuration: the slow tests, the real-time group, the 300 s kill |
| `docs/` | design documents and decisions; `docs/dev/` and `docs/user/` are these guides |
| `.beans/` | the work tracker (one Markdown file per work item); completed beans carry change summaries |
| `clippy.toml` | the lint that forbids host code from using the OS clock, sleeps and blocking primitives directly |
| `AGENTS.md` | working rules, repo map and docs index for the agents that write the code |

## Crates and their dependencies

The crates fall into three groups: **device crates** (`no_std`, no
allocation, also compiled into firmware), **host crates**, and the
**simulator**, which joins the two by running the device logic on a PC.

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
    fwb["kiseki-fwbuild<br/>cargo build-fw"]:::host
    flash["kiseki-flash"]:::host
    uf2["kiseki-uf2"]:::host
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
```

Not drawn, to keep the pictures readable: the firmware and the simulator also
use `kiseki-fw-support` directly; `kiseki-host` uses `kiseki-proto`,
`kiseki-motion-eval`, `kiseki-link` and `kiseki-time`; every host crate that
waits or sleeps uses `kiseki-time`; `kiseki-machine`, `kiseki-device` and `kiseki-printer` use
`kiseki-sim` (the machine only behind its `sim` feature); the firmware's
`build.rs` uses `kiseki-board` through `kiseki-fw-support`'s `build` feature.
`kiseki-monitor` depends on `kiseki-telemetry` and `kiseki-httpd` only: it is
a separate tool that reads a stream and shares no code with the host.
`kiseki-printer` sits on `kiseki-machine`, `kiseki-gcode`, `kiseki-api`,
`kiseki-httpd` and `kiseki-time`; `kiseki-cli` uses `kiseki-api` for its
client (`client.rs`, `console.rs`).

### Device crates

| crate | contents | start reading at |
|---|---|---|
| [`kiseki-proto`](../../crates/kiseki-proto/src/lib.rs) | the wire types, which are the schema; the endpoint and topic tables (`ENDPOINTS`, `TOPICS_OUT`, `TOPICS_IN`); `SCHEMA_HASH`; `Header`, `encode`, `decode`; the stable identify in `identity.rs`; the `kiseki-schema-dump` binary | the `kiseki_endpoints!` table near the end of `lib.rs` |
| [`kiseki-motion-eval`](../../crates/kiseki-motion-eval/src/lib.rs) | the one definition of how a segment becomes motor position: `Segment`, `validate`, `prepare`, `Evaluator` | the module documentation at the top of `lib.rs` |
| [`kiseki-link`](../../crates/kiseki-link/src/lib.rs) | the `Link` trait; stream framing (`cobs.rs`); CAN framing (`can.rs`) and discovery (`can_discovery.rs`); host-side links: in-memory (`mem.rs`), virtual-time (`vlink.rs`), serial (`serial.rs`), SocketCAN | `lib.rs` for the traits, then `cobs.rs` |
| [`kiseki-fw-core`](../../crates/kiseki-fw-core/src/lib.rs) | all device logic that does not touch hardware, as three cores (`motion.rs`, `house.rs`, `link.rs`) joined by `shared.rs`; `ctx.rs` runs them as the firmware and the simulator do; `Device` in `lib.rs` (test builds only) runs them under one lock for fw-core's functional tests | the module documentation of `lib.rs`, then `ctx.rs` |
| [`kiseki-fw-support`](../../fw/kiseki-fw-support/src/lib.rs) | host-testable firmware pieces: SPSC rings (`spsc.rs`), the interrupt-owned cell (`irq_cell.rs`), step pulse generation (`step.rs`), the overrun guard (`tick_guard.rs`), the logger's ring rules (`log_ring.rs`), CAN bit timing, boot checks, the LDC1612 register model and driver task shared by both firmware crates (`ldc1612_task.rs`), the timed step intervals (`step_interval.rs`), the board-to-resource tables used by `build.rs` (`tables.rs`) | `step.rs` and `spsc.rs` |

`kiseki-fw-support` lives under `fw/` but is also a path dependency of
`kiseki-fw-core` and `kiseki-sim`, so the root workspace compiles it too.

### Firmware workspace (`fw/`)

| path | contents |
|---|---|
| [`fw/kiseki-fw-stm32`](../../fw/kiseki-fw-stm32/src/main.rs) | the one firmware crate for every STM32 family (Embassy HAL). Boards differ only in data generated from the board file by `build.rs`; chip families differ in `src/chip/<family>.rs` (G0B1 in `g0.rs`, H723 in `h7.rs`) |
| [`fw/kiseki-fw-rp`](../../fw/kiseki-fw-rp/src/main.rs) | the RP2040 firmware (`cargo build-rp`): a probe-only device for the BTT Eddy USB, fw-core with no motors, 1 MHz device tick, USB CDC-ACM, LDC1612 on I2C0 ([`docs/rp2040.md`](../rp2040.md)) |
| `fw/kiseki-fw-support` | see above |
| `fw/step-time-bench` | a standalone Cortex-M0+ benchmark of the timed step placement code, part of the in-progress step-timing work (chapter 6) |
| `fw/check-tick-code.sh` | disassembles the SKR image and fails when the motion tick's code calls wide-arithmetic helpers or outgrows its bounds (chapter 10) |
| [`fw/README.md`](../../fw/README.md) | the firmware reference: every build option, flashing, behaviour notes |

The firmware source files, one line each, are listed in chapter 5.

### Host crates

| crate | contents | start reading at |
|---|---|---|
| [`kiseki-time`](../../crates/kiseki-time/src/lib.rs) | `Clock` (real or virtual), `Monitor`, `Lock`, `World`: every host timer, sleep and blocking wait goes through it | the module documentation |
| [`kiseki-host`](../../crates/kiseki-host/src/lib.rs) | `Client` (requests, events), `clock.rs` (`ClockModel`), `motion.rs` (`Mirror`, `Streamer`), `relay.rs` (`Hub`: reader and writer threads per link, stop relay), `trigger.rs` (triggered moves), `tmc2209.rs` (driver configuration), `can_discovery.rs`, `inflight.rs` (reply matching), `dynamic.rs` (calls by name from a schema file) | `lib.rs` `Client`, then `clock.rs` |
| [`kiseki-kdl`](../../crates/kiseki-kdl/src/lib.rs) | strict KDL parsing shared by both file formats: diagnostics with locations, did-you-mean, include/replace/remove layering | `lib.rs` |
| [`kiseki-board`](../../crates/kiseki-board/src/lib.rs) | loads and validates board files; `Board::hash()` and the per-link `Device::build_hash()`; the device-instance view used by host and firmware build; `build_options` (the `KISEKI_*` firmware options as one value, `BuildOptions::build_hash`) and `build_target` (chip to crate, target, feature, profile) | `model.rs` |
| [`kiseki-config`](../../crates/kiseki-config/src/lib.rs) | loads a printer config and validates it against the board files; typed result `PrinterConfig`; `firmware_options`: the build options a device of the config needs (shared by `cargo build-fw` and the host's build-hash check) | `lib.rs`, then `parse.rs` |
| [`kiseki-thermal`](../../crates/kiseki-thermal/src/lib.rs) | pure thermal maths: sensor curves, controllers, model fit, runaway monitor, simulated plant | `sensor.rs`, `control.rs` |
| [`kiseki-machine`](../../crates/kiseki-machine/src/machine.rs) | the machine layer: bring-up, state machine, faults, kinematics, the print-time queue (`queue.rs`), lookahead, segment generation (`trajectory.rs`), homing, probe, Z tilt, bed mesh, thermal control, the telemetry tap | `machine.rs` `State` and `Machine`, then `queue.rs` |
| [`kiseki-gcode`](../../crates/kiseki-gcode/src/lib.rs) | G-code parsing and modal state (`Interpreter`), the print job runner (`job.rs`) | the table at the top of `lib.rs` |
| [`kiseki-cli`](../../crates/kiseki-cli/src/main.rs) | the printer client: commands over the daemon's socket (`client.rs`: a `Transport` (the socket, or an in-process `LocalClient` in the tests), `Conn`, one function per command) and the interactive `console` (`console.rs`: one connection, a watcher that sends `estop`/`abort` while a line waits; `editor.rs` and `term.rs`: the line editor on a terminal; `tui.rs`: the full-screen `tui`), rendering from `kiseki_api::text` | the usage text at the top of `main.rs` and `client.rs` |
| [`kiseki-device`](../../crates/kiseki-device/src/main.rs) | the device-level debug tool: single-device commands in `main.rs`, `bench.rs`, `devices_cmd.rs`, `can_open.rs` | the usage text at the top of `main.rs` |
| [`kiseki-telemetry`](../../crates/kiseki-telemetry/src/lib.rs) | the record types of the telemetry tap (newline-delimited JSON) | `lib.rs` |
| [`kiseki-monitor`](../../crates/kiseki-monitor/src/main.rs) | the separate live-statistics tool: terminal UI, record and replay, WebSocket feed and static files for the web UI | `main.rs` |
| [`kiseki-httpd`](../../crates/kiseki-httpd/src/lib.rs) | small synchronous HTTP front shared by the monitor and the daemon: accept loop, request head, replies, static files, WebSocket upgrade with an `Origin` hook | `lib.rs` |
| [`kiseki-api`](../../crates/kiseki-api/src/lib.rs) | wire types of the daemon API: envelope, methods and their classes, results, errors, topics, the state document; fixture for the web types | `lib.rs`, `tests/fixture.rs` |
| [`kiseki-fwbuild`](../../crates/kiseki-fwbuild/src/main.rs) | `cargo build-fw`: resolves a board's or a printer config device's build options into an options file, picks crate, target and profile, runs cargo in `fw/` (UF2 for the RP2040); `--print` builds nothing; `--flash` hands the image to `kiseki-flash` | `fw/README.md` "The build tool", chapter 11 |
| [`kiseki-uf2`](../../crates/kiseki-uf2/src/lib.rs) | `kiseki-uf2 IN.elf OUT.uf2` and a library: the ELF's `PT_LOAD` segments (`load_segments`), the RP2040's flash pages with erratum RP2040-E14 filled (`flash_pages`, `rp2040_pages`), the UF2 file (`to_uf2`, `rp2040_uf2`), a structure check (`check`; E14 only for the RP2040 family id); no dependencies | `lib.rs` |
| [`kiseki-flash`](../../crates/kiseki-flash/src/lib.rs) | the flash step behind `cargo build-fw --flash`, a library with no CLI: `plan` and `flash` over an `Env` trait (the one place that touches the system). Slice 1 probe-rs (`flow.rs`), slice 2 Katapult over USB (`katflow.rs`, `katapult/`: protocol, client, simulated Katapult), slice 3 the RP2040 ROM bootloader (`rpflow.rs`; `picoboot/`: PICOBOOT encoding `proto.rs`, client and `write_image` `client.rs`, simulated ROM `sim.rs`, the real nusb backend `usb.rs`; `usb.rs` the sysfs scan and the `--uf2-dir` write), slice 4 Katapult over CAN (`canflow.rs`; `katapult/can.rs`: admin ids, query, set node id, the node byte stream; `katapult/cansim.rs`: a simulated Katapult CAN node). The RP2040 path and the Katapult-over-USB client (test 45) have run on hardware, the others on the simulator and fakes only: `docs/firmware-flash-proposal.md` | `lib.rs`, then `flow.rs` |
| [`kiseki-printer`](../../crates/kiseki-printer/src/lib.rs) | the host daemon, slices 1 to 3b and eddy calibration (simulator or real devices): command, intake, files, journal and publisher threads on `kiseki-time`, Unix socket and WebSocket server, uploads, the job journal, eddy sessions (`eddy.rs`), API values of machine data (`convert.rs`), the one-shot `check`/`run`/`exec` loops with their exit codes and signals (`oneshot.rs`), the `kiseki-printer` binary (daemon by default) | `core.rs`, `oneshot.rs`, `server.rs`, `main.rs` |

### Simulator

[`kiseki-sim`](../../crates/kiseki-sim/src/lib.rs) runs `kiseki-fw-core`'s
split contexts (`MotionCtx`/`LinkCtx`) with a simulated, deliberately drifting clock, simulated TMC2209
register files (`tmc.rs`), a simulated LDC1612 (`probe.rs`), a thermal plant
(`thermal.rs`) and a model of the firmware's transmit queue (`SimTx`). It runs
on a thread in real time or as events of a virtual-time `World`. The
`kiseki-sim` binary serves one simulated device on a pty or a SocketCAN
interface. `kiseki_machine::sim` (feature `sim`) builds a whole simulated
printer from a printer config. Chapter 10 has the details.

## Data files

| path | format | read by |
|---|---|---|
| `configs/boards/*.board.kdl` | board definition ([`docs/board-definition.md`](../board-definition.md)) | `kiseki-board`; through it the firmware `build.rs` and `kiseki-config` |
| `configs/printers/*.kdl` | printer config, format 1 ([`docs/config.md`](../config.md)) | `kiseki-config` |
| `configs/sim/` | simulator-only board files (`simulated #true`) and the example printers that need them (`corexy-4z-ebb36.kdl`, `sovol-zero-sim.kdl` with its dense test jobs) | `kiseki-config`; a bare board id is searched in `--board-dir`, the config's directory, `boards/`, `../boards/` |
| `configs/printers/*.gcode` | test programs; `test-print.gcode` is generated by `cargo run -p kiseki-gcode --example gen_test_print` | `kiseki-printer run`/`exec --file`, tests |
| `schema-out/` (ignored) | schema files written by `kiseki-schema-dump`, read by `kiseki-device call` only for a device on another schema than the binary | `kiseki_host::load_schema` |

A board file's id is its file stem. The firmware is built from one board file
for one of its links and reports a *device build hash* at identify: the board
file's hash combined with the link name and the image's firmware build
options. The host computes the same hash from the board file, link and
`firmware { }` options the printer config names and refuses a mismatch, so
an image built with other options than the config asks for is caught at
connect.

## Documents

`docs/decisions.md` holds the decisions that constrain future work, the
`unsafe` register and the open questions. The subject documents
(`protocol.md`, `motion.md`, `thermal.md`, ...) hold the detail and are
linked from the chapters of this guide. Every hardware test is an `hwtest NNN` bean
(`docs/hardware-test-queue.md` has the common setup); chapter 12 summarises them.

## Work tracking

Work items are *beans*: Markdown files in `.beans/` managed by the `beans`
CLI (`beans list`, `beans show <id>`). Ids look like `ksk-2823` or
`blt-omot` (`blt` is the project's earlier prefix). A completed bean ends
with a "Summary of Changes" section, which is the record of why code looks as
it does. Documents and code comments cite beans by id.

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
